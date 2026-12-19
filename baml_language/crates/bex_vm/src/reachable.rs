use bex_vm_types::{
    HeapPtr, Object,
    types::{Edge, EdgeKind},
};
use indexmap::IndexMap;

use crate::BexVm;

#[must_use]
pub fn is_statically_declared(ty: &bex_vm_types::RealizedTy) -> bool {
    let mut all_static = true;
    ty.visit_heads(&mut |head| {
        all_static &= !head.tag().is_dynamic();
    });
    all_static
}

#[must_use]
pub fn runtime_definitions(vm: &BexVm, ty: &bex_vm_types::RealizedTy) -> Vec<HeapPtr> {
    runtime_definitions_under_permit(&vm.heap, ty, vm.proof())
}

#[must_use]
pub fn runtime_definitions_under_permit(
    heap: &bex_heap::BexHeap,
    ty: &bex_vm_types::RealizedTy,
    _permit: bex_heap::PermitProof<'_>,
) -> Vec<HeapPtr> {
    let mut found = Vec::new();
    let mut pending = Vec::new();
    ty.visit_heads(&mut |head| {
        if head.is_resolved() {
            pending.push(head.ptr());
        }
    });
    pending.reverse();
    while let Some(ptr) = pending.pop() {
        if heap.is_compile_time_ptr(ptr) || found.contains(&ptr) {
            continue;
        }
        found.push(ptr);
        let mut next = Vec::new();
        #[expect(unsafe_code, reason = "reading a declaration under a held permit")]
        let object = unsafe { ptr.get() };
        bex_vm_types::head_walk::visit_object_heads(object, &mut |head| {
            if head.is_resolved() {
                next.push(head.ptr());
            }
        });
        next.reverse();
        pending.extend(next);
    }
    found
}

#[must_use]
pub fn runtime_nominals(vm: &BexVm, ty: &bex_vm_types::RealizedTy) -> (Vec<HeapPtr>, Vec<HeapPtr>) {
    runtime_nominals_under_permit(&vm.heap, ty, vm.proof())
}

#[must_use]
pub fn runtime_nominals_under_permit(
    heap: &bex_heap::BexHeap,
    ty: &bex_vm_types::RealizedTy,
    permit: bex_heap::PermitProof<'_>,
) -> (Vec<HeapPtr>, Vec<HeapPtr>) {
    let mut classes = Vec::new();
    let mut enums = Vec::new();
    for ptr in runtime_definitions_under_permit(heap, ty, permit) {
        #[expect(unsafe_code, reason = "reading a declaration under a held permit")]
        match unsafe { ptr.get() } {
            Object::Class(_) => classes.push(ptr),
            Object::Enum(_) => enums.push(ptr),
            _ => {}
        }
    }
    (classes, enums)
}

#[must_use]
pub fn declarations_reached(
    vm: &BexVm,
    ty: &bex_vm_types::RealizedTy,
    follow: impl Fn(&Object, &mut dyn FnMut(&bex_vm_types::TypeHead)),
) -> Vec<HeapPtr> {
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pending = Vec::new();
    ty.visit_heads(&mut |head| {
        if head.is_resolved() {
            pending.push(head.ptr());
        }
    });
    pending.reverse();
    while let Some(ptr) = pending.pop() {
        if !seen.insert(ptr) {
            continue;
        }
        found.push(ptr);
        let mut next = Vec::new();
        follow(vm.get_object(ptr), &mut |head| {
            if head.is_resolved() {
                next.push(head.ptr());
            }
        });
        next.reverse();
        pending.extend(next);
    }
    found
}

#[must_use]
pub fn all_declarations(vm: &BexVm, ty: &bex_vm_types::RealizedTy) -> Vec<HeapPtr> {
    declarations_reached(vm, ty, |object, visit| {
        bex_vm_types::head_walk::visit_object_heads(object, &mut |head| visit(head));
    })
}

#[must_use]
pub fn all_nominals(vm: &BexVm, ty: &bex_vm_types::RealizedTy) -> (Vec<HeapPtr>, Vec<HeapPtr>) {
    let mut classes = Vec::new();
    let mut enums = Vec::new();
    for ptr in all_declarations(vm, ty) {
        match vm.get_object(ptr) {
            Object::Class(_) => classes.push(ptr),
            Object::Enum(_) => enums.push(ptr),
            _ => {}
        }
    }
    (classes, enums)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reached {
    Package(HeapPtr),
    Anonymous(HeapPtr),
}

#[must_use]
pub fn declared_in(object: &Object, declaration: HeapPtr) -> Option<Reached> {
    let in_package = |package: HeapPtr| {
        debug_assert!(
            !package.is_null(),
            "a loaded declaration's package is assigned"
        );
        Reached::Package(package)
    };
    match object {
        Object::Class(class) => Some(match class.owner.package() {
            Some(package) => in_package(package),
            None => Reached::Anonymous(declaration),
        }),
        Object::Enum(enm) => Some(match enm.owner.package() {
            Some(package) => in_package(package),
            None => Reached::Anonymous(declaration),
        }),
        Object::Interface(interface) => Some(in_package(interface.owner)),
        Object::TypeAlias(alias) => Some(in_package(alias.owner)),
        _ => None,
    }
}

#[must_use]
pub fn defined_in(vm: &BexVm, declarations: impl IntoIterator<Item = HeapPtr>) -> Vec<Reached> {
    let mut reached = Vec::new();
    for declaration in declarations {
        let where_ = declared_in(vm.get_object(declaration), declaration)
            .unwrap_or_else(|| unreachable!("a resolved head points at a declaration"));
        if !reached.contains(&where_) {
            reached.push(where_);
        }
    }
    reached
}

#[must_use]
pub fn declaration_edges(vm: &BexVm, declaration: HeapPtr) -> IndexMap<baml_type::Name, Edge> {
    let witnesses = match vm.get_object(declaration) {
        Object::Class(class) => class.owner.witnesses(),
        Object::Enum(enm) => enm.owner.witnesses(),
        _ => unreachable!("an anonymous declaration is a class or an enum"),
    };
    let mut heads = Vec::new();
    for ptr in std::iter::once(declaration).chain(witnesses.iter().copied()) {
        bex_vm_types::head_walk::visit_object_heads(vm.get_object(ptr), &mut |head| {
            if head.is_resolved() && head.ptr() != declaration {
                heads.push(head.ptr());
            }
        });
    }
    for &rule in witnesses {
        let Object::ImplRule(rule) = vm.get_object(rule) else {
            unreachable!("an anonymous declaration's witnesses are impl rules")
        };
        heads.push(rule.interface_head);
    }
    defined_in(vm, heads)
        .into_iter()
        .map(|reached| match reached {
            Reached::Package(target) | Reached::Anonymous(target) => target,
        })
        .filter(|&target| !vm.is_language_package(target))
        .enumerate()
        .map(|(index, target)| {
            (
                baml_type::Name::new(format!("${index}")),
                Edge {
                    target,
                    kind: EdgeKind::Dependency,
                },
            )
        })
        .collect()
}

#[must_use]
pub fn reached(vm: &BexVm, ty: &bex_vm_types::RealizedTy) -> Vec<Reached> {
    let mut heads = Vec::new();
    ty.visit_heads(&mut |head| {
        if head.is_resolved() {
            heads.push(head.ptr());
        }
    });
    for declaration in runtime_definitions(vm, ty) {
        bex_vm_types::head_walk::visit_object_heads(vm.get_object(declaration), &mut |head| {
            if head.is_resolved() {
                heads.push(head.ptr());
            }
        });
    }
    defined_in(vm, heads)
}
