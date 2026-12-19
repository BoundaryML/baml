use std::collections::HashSet;

use baml_base::{SourceFile, SourceRoot};
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{
        class_data, enum_data, file_classes, file_enums, file_interfaces, file_lets,
        file_type_aliases, interface_data, let_data, type_alias_data,
    },
    loc::FunctionLoc,
    package::{lang_roots, package_functions, visible_packages},
};
use baml_compiler2_hir_ty::{layout, lower::qualify_def};
use baml_compiler2_mir::RuntimeLowering;
use baml_linker_types::{EmittedPackage, ExportTable, LocalRef};
use bex_vm_types::{DeclPath, Object};

use crate::{
    ClassFieldSnapshot, LoweringError, OptLevel,
    items::{build_alias_object, build_class_object, build_enum_object, build_interface_def},
    refs::{LocalTables, Own, PackageRefs, function_path, item_path, unit_tag},
};

mod bodies;
mod finish;

use bodies::RefTables;

pub fn emit_package(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
) -> Result<EmittedPackage, LoweringError> {
    let module = baml_compiler2_mir::lower_package(db, root, opt)
        .as_ref()
        .map_err(|err| crate::package_lowering_error(db, root, err))?;
    if lang_roots(db).package_of(root).is_none() && module.has_rust() {
        let claimed = root.claim(db).identity.name;
        let name = claimed.or_else(|| root.self_name(db).map(|name| name.to_string()));
        return Err(LoweringError::RustNeedsNative(name));
    }
    let resolver = baml_compiler2_mir::BcuResolver::new(db, root, module)
        .map_err(|err| LoweringError::Internal(format!("resolving BCU module: {err}")))?;
    let class_fields = class_field_snapshot(db, visible_packages(db, root));
    let (types, refs) = type_pass(db, root)?;
    let bodies = bodies::emit_bodies(db, &resolver, module, &class_fields, &types, refs, opt);
    Ok(finish::finish(
        db,
        &resolver,
        module,
        &class_fields,
        types,
        bodies,
        opt,
    ))
}

pub(crate) fn class_field_snapshot<'db>(
    db: &'db dyn crate::Db,
    roots: &[SourceRoot],
) -> ClassFieldSnapshot<'db> {
    let mut snapshot = ClassFieldSnapshot::new();
    for &root in roots {
        let lowering = RuntimeLowering::of(db, root);
        for class in layout::package_classes(db, root) {
            let fields = layout::class_fields(db, class)
                .iter()
                .map(|(name, ty)| (name.to_string(), lowering.convert(ty)))
                .collect();
            snapshot.insert(class, fields);
        }
    }
    snapshot
}

pub(crate) struct TypePass<'db> {
    pub(crate) root: SourceRoot,
    pub(crate) files: Vec<SourceFile>,
    pub(crate) tables: LocalTables<'db>,
    pub(crate) classes: Vec<Object>,
    pub(crate) enums: Vec<Object>,
    pub(crate) interfaces: Vec<Object>,
    pub(crate) aliases: Vec<Object>,
    pub(crate) exports: ExportTable,
    pub(crate) slotted: Vec<(FunctionLoc<'db>, DeclPath)>,
}

fn type_pass(
    db: &dyn crate::Db,
    root: SourceRoot,
) -> Result<(TypePass<'_>, RefTables), LoweringError> {
    let files: Vec<SourceFile> = root.files(db).clone();
    let lowering = RuntimeLowering::of(db, root);
    let mut tables = LocalTables::default();
    let mut exports = ExportTable::default();

    let mut slotted = Vec::new();
    for &function in package_functions(db, root) {
        let slot = u32::try_from(slotted.len()).expect("slots fit u32");
        let path = function_path(db, function);
        tables.function_slots.insert(function, slot);
        exports.globals.push((path.clone(), slot));
        slotted.push((function, path));
    }
    let mut lets = Vec::new();
    for &file in &files {
        for &binding in file_lets(db, file) {
            let slot = u32::try_from(slotted.len() + lets.len()).expect("slots fit u32");
            let head = qualify_def(db, Definition::Let(binding), &let_data(db, binding).name);
            tables.let_slots.insert(binding, slot);
            exports
                .globals
                .push((DeclPath::Let(item_path(&head)), slot));
            lets.push(binding);
        }
    }

    let mut class_locs = Vec::new();
    for &file in &files {
        for &class in file_classes(db, file) {
            let head = qualify_def(db, Definition::Class(class), &class_data(db, class).name);
            let k = u32::try_from(class_locs.len()).expect("bucket fits u32");
            tables.classes.insert(class, k);
            class_locs.push(class);
            exports
                .objects
                .push((DeclPath::Class(item_path(&head)), LocalRef::Class(k)));
        }
    }
    let mut enum_locs = Vec::new();
    for &file in &files {
        for &enum_loc in file_enums(db, file) {
            let head = qualify_def(
                db,
                Definition::Enum(enum_loc),
                &enum_data(db, enum_loc).name,
            );
            let k = u32::try_from(enum_locs.len()).expect("bucket fits u32");
            tables.enums.insert(enum_loc, k);
            enum_locs.push(enum_loc);
            exports
                .objects
                .push((DeclPath::Enum(item_path(&head)), LocalRef::Enum(k)));
        }
    }
    let mut interface_locs = Vec::new();
    for &file in &files {
        for &interface in file_interfaces(db, file) {
            let head = qualify_def(
                db,
                Definition::Interface(interface),
                &interface_data(db, interface).name,
            );
            let k = u32::try_from(interface_locs.len()).expect("bucket fits u32");
            tables.interfaces.insert(interface, k);
            interface_locs.push((interface, head.clone()));
            exports.objects.push((
                DeclPath::Interface(item_path(&head)),
                LocalRef::Interface(k),
            ));
        }
    }
    let mut alias_locs = Vec::new();
    let mut emitted_aliases = HashSet::new();
    for &file in &files {
        for &alias in file_type_aliases(db, file) {
            let head = qualify_def(
                db,
                Definition::TypeAlias(alias),
                &type_alias_data(db, alias).name,
            );
            if !lowering.aliases.recursive.contains(&head) || !emitted_aliases.insert(head.clone())
            {
                continue;
            }
            let k = u32::try_from(alias_locs.len()).expect("bucket fits u32");
            tables.aliases.insert(alias, k);
            alias_locs.push(alias);
            exports.objects.push((
                DeclPath::TypeAlias(item_path(&head)),
                LocalRef::TypeAlias(k),
            ));
        }
    }

    let bucket_index = |k: usize| u32::try_from(k).expect("bucket fits u32");
    let mut refs = PackageRefs::new(db, root, Own::Unit(&tables));
    let classes = class_locs
        .iter()
        .enumerate()
        .map(|(k, &class)| {
            let tag = unit_tag(LocalTables::class_object(bucket_index(k)));
            Object::Class(Box::new(build_class_object(
                db, class, &lowering, &mut refs, tag,
            )))
        })
        .collect();
    let enums = enum_locs
        .iter()
        .enumerate()
        .map(|(k, &enum_loc)| {
            let tag = unit_tag(tables.enum_object(bucket_index(k)));
            Object::Enum(Box::new(build_enum_object(db, enum_loc, tag)))
        })
        .collect();
    let interfaces = interface_locs
        .iter()
        .enumerate()
        .map(|(k, (interface, head))| {
            let tag = unit_tag(tables.interface_object(bucket_index(k)));
            Object::Interface(Box::new(build_interface_def(
                db, *interface, head, tag, &lowering, &mut refs,
            )))
        })
        .collect();
    let aliases = alias_locs
        .iter()
        .enumerate()
        .map(|(k, &alias)| {
            let tag = unit_tag(tables.alias_object(bucket_index(k)));
            Ok(Object::TypeAlias(Box::new(build_alias_object(
                db, alias, &lowering, &mut refs, tag,
            )?)))
        })
        .collect::<Result<Vec<_>, LoweringError>>()?;
    let refs = RefTables::of(refs);

    Ok((
        TypePass {
            root,
            files,
            tables,
            classes,
            enums,
            interfaces,
            aliases,
            exports,
            slotted,
        },
        refs,
    ))
}
