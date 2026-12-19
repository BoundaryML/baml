use std::sync::{Mutex, PoisonError};

use baml_type::DeclarationName;
use bex_vm_types::{Class, Enum, HeapPtr, Object, TypeHead};
use btel_snapshot::definition::{self, Declaration, Field, Head, Meta, Variant};
use btel_types::{Definition, DefinitionCell};
use rustc_hash::FxHashMap;

static MAKING: Mutex<()> = Mutex::new(());

unsafe fn recorded_media(head: &TypeHead) -> Option<baml_type::MediaKind> {
    if !head.is_resolved() {
        return None;
    }
    match unsafe { head.ptr().get() } {
        Object::Class(class) => class
            .media
            .filter(|kind| *kind != baml_type::MediaKind::Generic),
        _ => None,
    }
}

pub(super) unsafe fn recorded_template(
    ty: &bex_vm_types::TyTemplate,
) -> baml_type::RecordedTemplate<TypeHead> {
    unsafe { media_in_template(&baml_type::RecordedTemplate::from(ty.clone())) }
}

unsafe fn media_in_template(
    ty: &baml_type::RecordedTemplate<TypeHead>,
) -> baml_type::RecordedTemplate<TypeHead> {
    if let baml_type::RecordedTemplate::Class(head, _) = ty
        && let Some(kind) = unsafe { recorded_media(head) }
    {
        return baml_type::RecordedTemplate::Media(kind);
    }
    ty.map_children(&mut |child| unsafe { media_in_template(child) })
}

pub(super) unsafe fn recorded_realized(
    ty: &bex_vm_types::RealizedTy,
) -> baml_type::RecordedTy<TypeHead> {
    unsafe { media_in_realized(&baml_type::RecordedTy::from(ty.clone())) }
}

unsafe fn media_in_realized(
    ty: &baml_type::RecordedTy<TypeHead>,
) -> baml_type::RecordedTy<TypeHead> {
    if let baml_type::RecordedTy::Class(head, _) = ty
        && let Some(kind) = unsafe { recorded_media(head) }
    {
        return baml_type::RecordedTy::Media(kind);
    }
    ty.map_children(&mut |child| unsafe { media_in_realized(child) })
}

unsafe fn cell<'a>(ptr: HeapPtr) -> Option<&'a DefinitionCell> {
    match unsafe { ptr.get() } {
        Object::Class(class) => Some(&class.telemetry_definition),
        Object::Enum(enm) => Some(&enm.telemetry_definition),
        _ => None,
    }
}

#[inline]
pub(super) unsafe fn of<'a>(ptr: HeapPtr) -> Option<&'a Definition> {
    let cell = unsafe { cell(ptr) }?;
    Some(unsafe { in_cell(ptr, cell) })
}

#[inline]
pub(super) unsafe fn in_cell(ptr: HeapPtr, cell: &DefinitionCell) -> &Definition {
    match cell.get() {
        Some(definition) => definition,
        None => unsafe { make(ptr, cell) },
    }
}

#[cold]
#[inline(never)]
unsafe fn make(ptr: HeapPtr, cell: &DefinitionCell) -> &Definition {
    {
        let _making = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(definition) = cell.get() {
            return definition;
        }
        if !unsafe { alone(ptr) } {
            unsafe { Search::default().run(ptr) };
            return cell
                .get()
                .unwrap_or_else(|| unreachable!("the search makes the group of its start"));
        }
    }
    let declaration = match unsafe { ptr.get() } {
        Object::Class(class) => Declaration::Class(class_definition(class, &|_| None)),
        Object::Enum(enm) => Declaration::Enum(enum_definition(enm)),
        _ => unreachable!("only a class or enum has a definition"),
    };
    cell.set(definition::single(&declaration))
}

unsafe fn alone(ptr: HeapPtr) -> bool {
    match unsafe { ptr.get() } {
        Object::Class(class) => class.declared_fields().iter().all(|field| {
            let mut defined = true;
            field.field_template.visit_heads(&mut |head| {
                defined &= !head.is_resolved()
                    || unsafe { self::cell(head.ptr()) }.is_none_or(|cell| cell.get().is_some());
            });
            defined
        }),
        Object::Enum(_) => true,
        _ => false,
    }
}

struct Node {
    ptr: HeapPtr,
    index: u32,
    lowlink: u32,
    on_stack: bool,
    position: Option<u32>,
}

#[derive(Default)]
struct Search {
    nodes: Vec<Node>,
    by_ptr: FxHashMap<HeapPtr, usize>,
    stack: Vec<usize>,
    path: Vec<(usize, usize, usize)>,
    successors: Vec<HeapPtr>,
    members: Vec<HeapPtr>,
}

impl Search {
    unsafe fn run(&mut self, start: HeapPtr) {
        unsafe { self.enter(start) };
        while let Some((node, next, end)) = self.path.last_mut() {
            let node = *node;
            if *next < *end {
                let target = self.successors[*next];
                *next += 1;
                match self.by_ptr.get(&target) {
                    None => unsafe { self.enter(target) },
                    Some(&seen) if self.nodes[seen].on_stack => {
                        let reached = self.nodes[seen].index;
                        let lowlink = &mut self.nodes[node].lowlink;
                        *lowlink = (*lowlink).min(reached);
                    }
                    Some(_) => {}
                }
                continue;
            }
            self.path.pop();
            if self.nodes[node].lowlink == self.nodes[node].index {
                unsafe { self.complete(node) };
            }
            if let Some((parent, ..)) = self.path.last() {
                let lowlink = self.nodes[node].lowlink;
                let parent = &mut self.nodes[*parent].lowlink;
                *parent = (*parent).min(lowlink);
            }
        }
    }

    unsafe fn enter(&mut self, ptr: HeapPtr) {
        let at = self.nodes.len();
        let index = u32::try_from(at).expect("bounded declarations");
        self.nodes.push(Node {
            ptr,
            index,
            lowlink: index,
            on_stack: true,
            position: None,
        });
        self.by_ptr.insert(ptr, at);
        self.stack.push(at);
        let start = self.successors.len();
        if let Object::Class(class) = unsafe { ptr.get() } {
            for field in class.declared_fields() {
                field.field_template.visit_heads(&mut |head| {
                    if head.is_resolved()
                        && unsafe { cell(head.ptr()) }.is_some_and(|cell| cell.get().is_none())
                    {
                        self.successors.push(head.ptr());
                    }
                });
            }
        }
        self.path.push((at, start, self.successors.len()));
    }

    fn position(&self, ptr: HeapPtr) -> Option<u32> {
        self.by_ptr
            .get(&ptr)
            .and_then(|&node| self.nodes[node].position)
    }

    unsafe fn complete(&mut self, first: usize) {
        self.members.clear();
        loop {
            let member = self
                .stack
                .pop()
                .unwrap_or_else(|| unreachable!("a group's first member is on the stack"));
            let node = &mut self.nodes[member];
            node.on_stack = false;
            node.position = Some(u32::try_from(self.members.len()).expect("bounded group"));
            self.members.push(node.ptr);
            if member == first {
                break;
            }
        }
        let declarations: Vec<_> = self
            .members
            .iter()
            .map(|ptr| match unsafe { ptr.get() } {
                Object::Class(class) => {
                    Declaration::Class(class_definition(class, &|ptr| self.position(ptr)))
                }
                Object::Enum(enm) => Declaration::Enum(enum_definition(enm)),
                _ => unreachable!("only declarations are searched"),
            })
            .collect();
        for (ptr, definition) in self.members.iter().zip(definition::group(&declarations)) {
            if let Some(cell) = unsafe { cell(*ptr) } {
                cell.set(definition);
            }
        }
        for ptr in &self.members {
            let node = self.by_ptr[ptr];
            self.nodes[node].position = None;
        }
    }
}

fn meta<'a>(
    description: Option<&'a String>,
    alias: Option<&'a String>,
    docstring: Option<&'a String>,
    other: &'a indexmap::IndexMap<String, String>,
) -> Meta<&'a str> {
    Meta {
        description: description.map(String::as_str),
        alias: alias.map(String::as_str),
        docstring: docstring.map(String::as_str),
        attributes: other
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect(),
    }
}

fn class_definition<'a>(
    class: &'a Class,
    position: &impl Fn(HeapPtr) -> Option<u32>,
) -> definition::Class<baml_type::RecordedTemplate<Head<'a>>, &'a str, DeclarationName> {
    definition::Class {
        name: class.name(),
        type_params: u32::try_from(class.generic_param_count).expect("bounded generics"),
        meta: meta(
            class.description.as_ref(),
            class.alias.as_ref(),
            class.docstring.as_ref(),
            &class.other,
        ),
        stream_done: class.stream_done,
        fields: if class
            .media
            .and_then(baml_type::MediaKind::concrete)
            .is_some()
        {
            Vec::new()
        } else {
            class
                .declared_fields()
                .iter()
                .map(|field| Field {
                    name: field.name.as_str(),
                    ty: unsafe { recorded_template(&field.field_template) }
                        .map_heads(&mut |head: &TypeHead| group_head(head, position)),
                    meta: meta(
                        field.description.as_ref(),
                        field.alias.as_ref(),
                        field.docstring.as_ref(),
                        &field.other,
                    ),
                    skip: field.skip,
                    stream_done: field.stream_done,
                    must_exist: field.must_exist,
                })
                .collect()
        },
    }
}

fn enum_definition(enm: &Enum) -> definition::Enum<&str, DeclarationName> {
    definition::Enum {
        name: enm.name(),
        meta: meta(
            enm.description.as_ref(),
            enm.alias.as_ref(),
            enm.docstring.as_ref(),
            &enm.other,
        ),
        variants: enm
            .variants
            .iter()
            .map(|variant| Variant {
                name: variant.name.as_str(),
                meta: meta(
                    variant.description.as_ref(),
                    variant.alias.as_ref(),
                    variant.docstring.as_ref(),
                    &variant.other,
                ),
                skip: variant.skip,
            })
            .collect(),
    }
}

fn group_head<'a>(head: &TypeHead, position: &impl Fn(HeapPtr) -> Option<u32>) -> Head<'a> {
    if !head.is_resolved() {
        unreachable!("a live declaration's field names a declaration");
    }
    if let Some(position) = position(head.ptr()) {
        return Head::Member(position);
    }
    let defined = |cell: &'a DefinitionCell| {
        cell.get()
            .unwrap_or_else(|| unreachable!("a group's dependencies are made before it"))
    };
    match unsafe { head.ptr().get() } {
        Object::Class(class) => Head::Defined(class.name(), defined(&class.telemetry_definition)),
        Object::Enum(enm) => Head::Defined(enm.name(), defined(&enm.telemetry_definition)),
        Object::Interface(iface) => Head::Named(iface.name()),
        Object::TypeAlias(alias) => Head::Named(alias.name()),
        _ => unreachable!("a live declaration's field names a declaration"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier, Weak};

    use baml_type::{Name, RuntimeTy, TyTemplate as Template, typetag::TypeTag};
    use bex_vm_types::{ClassField, types::Owner};
    use btel_types::DefinitionBlob;
    use indexmap::IndexMap;

    use super::*;

    fn class(name: &str, tag: i64) -> Object {
        Object::Class(Box::new(Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new(name)),
            body: bex_vm_types::ClassBody::Fields(Vec::new()),
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            stream_done: false,
            type_tag: TypeTag::from_i64(tag),
            cleanup: None,
            generic_param_count: 0,
            owner: Owner::anonymous(),
            methods: IndexMap::new(),
            telemetry_definition: DefinitionCell::default(),
            redact: false,
        }))
    }

    fn add_optional_field(ptr: HeapPtr, name: &str, target: HeapPtr, tag: i64) {
        let head = TypeHead::new(target, TypeTag::from_i64(tag));
        let Object::Class(class) = (unsafe { ptr.get_mut() }) else {
            unreachable!()
        };
        let bex_vm_types::ClassBody::Fields(fields) = &mut class.body else {
            unreachable!()
        };
        fields.push(ClassField {
            name: name.into(),
            field_type: RuntimeTy::Null,
            field_template: Template::Union(Box::new([
                Template::Class(head, Box::new([])),
                Template::Null,
            ])),
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            skip: false,
            stream_done: false,
            must_exist: false,
            runtime_type: None,
            json_fallback: false,
            json_flatten: false,
            json_rename: None,
            json_omit_null: false,
            redact: false,
        });
    }

    fn left_right(vm: &mut crate::BexVm, tag: i64) -> (HeapPtr, HeapPtr) {
        let left = vm.tlab.alloc(class("Left", tag));
        let right = vm.tlab.alloc(class("Right", tag + 1));
        add_optional_field(left, "right", right, tag + 1);
        add_optional_field(right, "left", left, tag);
        (left, right)
    }

    fn definition(ptr: HeapPtr) -> Definition {
        unsafe { of(ptr) }.unwrap().clone()
    }

    #[test]
    fn a_definition_is_made_once_and_kept_on_its_declaration() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let person = vm.tlab.alloc(class("Person", 1000));
        let first = definition(person);
        let again = definition(person);
        assert!(Arc::ptr_eq(&first.group, &again.group));
        let cell = unsafe { cell(person) }.unwrap();
        assert!(Arc::ptr_eq(&cell.get().unwrap().group, &first.group));
        let text = vm.tlab.alloc_string("not a declaration");
        assert!(unsafe { of(text) }.is_none());
    }

    #[test]
    fn mutually_recursive_declarations_share_one_group_from_either_start() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let (left, right) = left_right(&mut vm, 2000);
        let (other_left, other_right) = left_right(&mut vm, 3000);
        let from_left = definition(left);
        assert!(unsafe { cell(right) }.unwrap().get().is_some());
        let from_right = definition(other_right);
        assert!(unsafe { cell(other_left) }.unwrap().get().is_some());
        assert_eq!(from_left.group.id(), from_right.group.id());
        assert_eq!(from_left.member, definition(other_left).member);
        assert_eq!(definition(right).member, from_right.member);
        assert_ne!(from_left.member, from_right.member);
        assert!(from_left.group.children().is_empty());
    }

    #[test]
    fn a_group_names_the_groups_its_fields_use() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let (left, _) = left_right(&mut vm, 4000);
        let holder = vm.tlab.alloc(class("Holder", 4100));
        add_optional_field(holder, "left", left, 4000);
        let holder = definition(holder);
        let children: Vec<_> = holder.group.children().iter().map(|c| c.id()).collect();
        assert_eq!(children, vec![definition(left).group.id()]);
    }

    fn collect(vm: &mut crate::BexVm, roots: &[HeapPtr]) -> Vec<HeapPtr> {
        let (_, roots, _) = unsafe { vm.heap.collect_garbage(roots) };
        roots
    }

    #[test]
    fn a_collected_declaration_drops_its_definition() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let kept = vm.tlab.alloc(class("Kept", 5000));
        let kept_group = Arc::downgrade(&definition(kept).group);
        let mut dropped: Vec<Weak<DefinitionBlob>> = Vec::new();
        for n in 0..200 {
            let temporary = vm.tlab.alloc(class(&format!("Temp{n}"), 5100 + n));
            dropped.push(Arc::downgrade(&definition(temporary).group));
        }
        let mut roots = vec![kept];
        for _ in 0..2 {
            roots = collect(&mut vm, &roots);
        }
        assert!(dropped.iter().all(|group| group.upgrade().is_none()));
        let kept_group = kept_group
            .upgrade()
            .expect("a live class keeps its definition");
        assert!(Arc::ptr_eq(&definition(roots[0]).group, &kept_group));
    }

    #[test]
    fn concurrent_first_sightings_publish_whole_groups() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        for round in 0..20 {
            let (left, right) = left_right(&mut vm, 6000 + round * 2);
            let barrier = Barrier::new(8);
            let seen: Vec<(Definition, Definition)> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..8)
                    .map(|thread| {
                        let barrier = &barrier;
                        scope.spawn(move || {
                            barrier.wait();
                            let (first, second) = if thread % 2 == 0 {
                                (left, right)
                            } else {
                                (right, left)
                            };
                            let first = definition(first);
                            let second = definition(second);
                            if thread % 2 == 0 {
                                (first, second)
                            } else {
                                (second, first)
                            }
                        })
                    })
                    .collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            let (left, right) = &seen[0];
            assert!(Arc::ptr_eq(&left.group, &right.group));
            assert_ne!(left.member, right.member);
            for (l, r) in &seen {
                assert!(Arc::ptr_eq(&l.group, &left.group) && l.member == left.member);
                assert!(Arc::ptr_eq(&r.group, &right.group) && r.member == right.member);
            }
        }
    }
}
