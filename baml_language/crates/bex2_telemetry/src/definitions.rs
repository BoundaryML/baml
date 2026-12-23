//! Encode the declarations reached by a native capture. The graph and its
//! addresses are local to the capture, which holds the mutator throughout.

use std::collections::HashMap;

use baml_type::{DeclarationName, RecordedTemplate};
use bex2_heap_types::{ClassObject, EnumObject, Object, ObjectLayout, ThinPtr};
use btel_snapshot::definition::{
    self, Class, Declaration, Enum, Field, Head, Member, Meta, Variant,
};
use btel_types::Definition;

use crate::value::type_name;

const MAX_DECLARATIONS: usize = 128;
const MAX_MEMBERS: usize = 2048;

type DeclarationPtr = ThinPtr<Object>;

#[derive(Default)]
pub(super) struct Definitions {
    encoded: HashMap<usize, Definition>,
}

impl Definitions {
    pub(super) fn get_or_encode(&mut self, ptr: DeclarationPtr) -> Option<&Definition> {
        if !self.encoded.contains_key(&address(ptr))
            && let Some(graph) = self.graph(ptr)
        {
            for group in components(&graph.edges) {
                let positions: HashMap<_, _> = group
                    .iter()
                    .enumerate()
                    .map(|(i, &node)| {
                        (
                            address(graph.nodes[node]),
                            u32::try_from(i).expect("bounded declarations"),
                        )
                    })
                    .collect();
                let members: Vec<_> = group
                    .iter()
                    .map(|&node| self.member(graph.nodes[node], &positions))
                    .collect();
                let encoded = definition::group(&members);
                for (&node, entry) in group.iter().zip(encoded) {
                    self.encoded.insert(address(graph.nodes[node]), entry);
                }
            }
        }
        self.encoded.get(&address(ptr))
    }

    fn graph(&self, root: DeclarationPtr) -> Option<Graph> {
        if !is_declaration(root) || self.encoded.len() >= MAX_DECLARATIONS {
            return None;
        }
        let mut graph = Graph {
            nodes: vec![root],
            edges: Vec::new(),
        };
        let mut indices = HashMap::from([(address(root), 0)]);
        let mut remaining_members = MAX_MEMBERS;
        let mut index = 0;
        while let Some(&ptr) = graph.nodes.get(index) {
            let mut edges = Vec::new();
            match unsafe { ptr.as_ref().layout() } {
                ObjectLayout::Class => {
                    let class = unsafe { ptr.cast::<ClassObject>().as_ref() };
                    remaining_members = remaining_members.checked_sub(class.fields().len())?;
                    for field in class.fields() {
                        let mut overflow = false;
                        field.ty.visit_heads(&mut |head| {
                            let target = head.declaration();
                            if overflow
                                || !is_declaration(target)
                                || self.encoded.contains_key(&address(target))
                            {
                                return;
                            }
                            if let Some(&next) = indices.get(&address(target)) {
                                edges.push(next);
                            } else if graph.nodes.len() + self.encoded.len() < MAX_DECLARATIONS {
                                edges.push(graph.nodes.len());
                                indices.insert(address(target), graph.nodes.len());
                                graph.nodes.push(target);
                            } else {
                                overflow = true;
                            }
                        });
                        if overflow {
                            return None;
                        }
                    }
                }
                ObjectLayout::Enum => {
                    let enm = unsafe { ptr.cast::<EnumObject>().as_ref() };
                    remaining_members = remaining_members.checked_sub(enm.variants().len())?;
                }
                _ => unreachable!("only class and enum declarations are collected"),
            }
            edges.sort_unstable();
            edges.dedup();
            graph.edges.push(edges);
            index += 1;
        }
        Some(graph)
    }

    fn member<'a>(
        &'a self,
        ptr: DeclarationPtr,
        positions: &HashMap<usize, u32>,
    ) -> Member<'a, String, DeclarationName> {
        let name = type_name(ptr).expect("class and enum declarations have names");
        match unsafe { ptr.as_ref().layout() } {
            ObjectLayout::Class => {
                let class = unsafe { ptr.cast::<ClassObject>().as_ref() };
                Declaration::Class(Class {
                    name,
                    type_params: u32::from(*class.type_args()),
                    meta: meta(
                        class.attrs().description.as_deref(),
                        class.attrs().alias.as_deref(),
                        class.docstring().as_deref(),
                    ),
                    stream_done: class.attrs().stream_done,
                    fields: class
                        .fields()
                        .iter()
                        .map(|field| Field {
                            name: field.name.to_string(),
                            ty: RecordedTemplate::from(field.ty.clone()).map_heads(&mut |head| {
                                let ptr = head.declaration();
                                if let Some(&position) = positions.get(&address(ptr)) {
                                    Head::Member(position)
                                } else {
                                    let name = type_name(ptr).unwrap_or_else(|| {
                                        DeclarationName::Anonymous(baml_type::Name::new("unknown"))
                                    });
                                    match self.encoded.get(&address(ptr)) {
                                        Some(entry) => Head::Defined(name, entry),
                                        None => Head::Named(name),
                                    }
                                }
                            }),
                            meta: meta(
                                field.attrs.description.as_deref(),
                                field.attrs.alias.as_deref(),
                                field.docstring.as_deref(),
                            ),
                            skip: field.attrs.skip,
                            stream_done: field.attrs.stream_done,
                            must_exist: field.attrs.must_exist,
                        })
                        .collect(),
                })
            }
            ObjectLayout::Enum => {
                let enm = unsafe { ptr.cast::<EnumObject>().as_ref() };
                Declaration::Enum(Enum {
                    name,
                    meta: meta(
                        enm.attrs().description.as_deref(),
                        enm.attrs().alias.as_deref(),
                        enm.docstring().as_deref(),
                    ),
                    variants: enm
                        .variants()
                        .iter()
                        .map(|variant| {
                            let variant = unsafe { variant.as_ref() };
                            Variant {
                                name: variant.name.to_string(),
                                meta: meta(
                                    variant.attrs.description.as_deref(),
                                    variant.attrs.alias.as_deref(),
                                    variant.docstring.as_deref(),
                                ),
                                skip: variant.attrs.skip,
                            }
                        })
                        .collect(),
                })
            }
            _ => unreachable!("only class and enum declarations are encoded"),
        }
    }
}

fn meta(description: Option<&str>, alias: Option<&str>, docstring: Option<&str>) -> Meta {
    Meta {
        description: description.map(str::to_owned),
        alias: alias.map(str::to_owned),
        docstring: docstring.map(str::to_owned),
        attributes: Vec::new(),
    }
}

fn address(ptr: DeclarationPtr) -> usize {
    ptr.addr().as_ptr().addr()
}

fn is_declaration(ptr: DeclarationPtr) -> bool {
    matches!(
        unsafe { ptr.as_ref().layout() },
        ObjectLayout::Class | ObjectLayout::Enum
    )
}

struct Graph {
    nodes: Vec<DeclarationPtr>,
    edges: Vec<Vec<usize>>,
}

/// Return strongly connected components with dependencies before their users.
fn components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut reverse = vec![Vec::new(); edges.len()];
    for (source, targets) in edges.iter().enumerate() {
        for &target in targets {
            reverse[target].push(source);
        }
    }
    let mut finished = Vec::with_capacity(edges.len());
    let mut visited = vec![false; edges.len()];
    let mut stack = Vec::new();
    for root in 0..edges.len() {
        if std::mem::replace(&mut visited[root], true) {
            continue;
        }
        stack.push((root, edges[root].iter()));
        while let Some((node, targets)) = stack.last_mut() {
            if let Some(&target) = targets.next() {
                if !std::mem::replace(&mut visited[target], true) {
                    stack.push((target, edges[target].iter()));
                }
            } else {
                finished.push(*node);
                stack.pop();
            }
        }
    }
    let mut groups = Vec::new();
    visited.fill(false);
    let mut pending = Vec::new();
    for root in finished.into_iter().rev() {
        if std::mem::replace(&mut visited[root], true) {
            continue;
        }
        let mut group = Vec::new();
        pending.push(root);
        while let Some(node) = pending.pop() {
            group.push(node);
            for &target in &reverse[node] {
                if !std::mem::replace(&mut visited[target], true) {
                    pending.push(target);
                }
            }
        }
        groups.push(group);
    }
    groups.reverse();
    groups
}
