use ::std::{collections::HashMap, marker::PhantomData};

use crate::{HeapPtr, Value};

pub trait RootVisitor {
    fn visit(&mut self, root: &mut HeapPtr);

    fn visit_weak(&mut self, root: &mut HeapPtr) -> bool;
}

pub trait Forwarding {
    fn forwarded(&self, ptr: HeapPtr) -> Option<HeapPtr>;
}

impl Forwarding for HashMap<HeapPtr, HeapPtr> {
    fn forwarded(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        self.get(&ptr).copied()
    }
}

pub trait Survival {
    fn survived(&self, ptr: HeapPtr) -> bool;
}

pub struct NothingCollected;

impl Survival for NothingCollected {
    fn survived(&self, _ptr: HeapPtr) -> bool {
        true
    }
}

pub struct CollectRoots<'a>(pub &'a mut Vec<HeapPtr>);

impl RootVisitor for CollectRoots<'_> {
    fn visit(&mut self, root: &mut HeapPtr) {
        self.0.push(*root);
    }

    fn visit_weak(&mut self, _root: &mut HeapPtr) -> bool {
        true
    }
}

pub struct ForwardRoots<'a> {
    forwarding: &'a dyn Forwarding,
    survival: &'a dyn Survival,
}

impl<'a> ForwardRoots<'a> {
    pub fn new(forwarding: &'a dyn Forwarding, survival: &'a dyn Survival) -> Self {
        Self {
            forwarding,
            survival,
        }
    }
}

impl RootVisitor for ForwardRoots<'_> {
    fn visit(&mut self, root: &mut HeapPtr) {
        match self.forwarding.forwarded(*root) {
            Some(moved) => *root = moved,
            None => debug_assert!(
                self.survival.survived(*root),
                "a strong root {root:?} the collection did not reach"
            ),
        }
    }

    fn visit_weak(&mut self, root: &mut HeapPtr) -> bool {
        if let Some(moved) = self.forwarding.forwarded(*root) {
            *root = moved;
            true
        } else {
            self.survival.survived(*root)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Weak(HeapPtr);

impl Weak {
    #[inline]
    pub fn new(ptr: HeapPtr) -> Self {
        Self(ptr)
    }

    #[inline]
    pub fn ptr(self) -> HeapPtr {
        self.0
    }

    #[must_use]
    pub fn visit(&mut self, visitor: &mut dyn RootVisitor) -> bool {
        visitor.visit_weak(&mut self.0)
    }
}

pub trait RootHaver: Send {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor);

    fn relocated(&mut self) {}

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }
}

pub trait RootHaverExt: RootHaver {
    fn collect_roots(&mut self, roots: &mut Vec<HeapPtr>);

    fn forward_roots(&mut self, forward: &mut ForwardRoots<'_>);
}

impl<T: RootHaver + ?Sized> RootHaverExt for T {
    fn collect_roots(&mut self, roots: &mut Vec<HeapPtr>) {
        self.visit_roots(&mut CollectRoots(roots));
    }

    fn forward_roots(&mut self, forward: &mut ForwardRoots<'_>) {
        self.visit_roots(forward);
        self.relocated();
    }
}

impl RootHaver for () {
    fn visit_roots(&mut self, _visitor: &mut dyn RootVisitor) {}
}

impl RootHaver for HeapPtr {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        visitor.visit(self);
    }
}

impl RootHaver for Value {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        if let Some(ptr) = self.as_object_ptr() {
            let mut moved = ptr;
            visitor.visit(&mut moved);
            if moved != ptr {
                *self = Value::object(moved);
            }
        }
    }
}

impl RootHaver for crate::TypeHead {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        self.visit_root(visitor);
    }
}

impl RootHaver for crate::RealizedTy {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        self.visit_heads_mut(&mut |head: &mut crate::TypeHead| head.visit_roots(visitor));
    }
}

impl RootHaver for crate::types::TypeValue {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        self.ty.visit_roots(visitor);
    }
}

impl<T: ?Sized + RootHaver> RootHaver for Box<T> {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        (**self).visit_roots(visitor);
    }
}

impl<T: RootHaver> RootHaver for [T] {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        for item in self {
            item.visit_roots(visitor);
        }
    }
}

impl<T: RootHaver> RootHaver for Vec<T> {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        self.as_mut_slice().visit_roots(visitor);
    }
}

impl<T: RootHaver> RootHaver for Option<T> {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        if let Some(item) = self {
            item.visit_roots(visitor);
        }
    }
}

impl<A: RootHaver, B: RootHaver> RootHaver for (A, B) {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        self.0.visit_roots(visitor);
        self.1.visit_roots(visitor);
    }
}

#[derive(Clone, Copy)]
pub struct PermitProof<'a> {
    _marker: PhantomData<&'a ()>,
}

impl PermitProof<'_> {
    #[inline]
    #[must_use]
    #[allow(unsafe_code, reason = "construction is the unsafety boundary")]
    pub const unsafe fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}
