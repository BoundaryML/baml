use std::ops::Deref;

use crate::{
    nodes::{Arenas, FileTree, NodeKind},
    token::TokenIdx,
    tree::{AnyNodeId, Bogus, Id, Missing, TokenRange, Visitor},
};

#[derive(Debug, Clone, Copy)]
pub struct CompleteTree<'t>(&'t FileTree);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Incomplete {
    pub node: AnyNodeId,
}

impl<'t> TryFrom<&'t FileTree> for CompleteTree<'t> {
    type Error = Incomplete;

    fn try_from(tree: &'t FileTree) -> Result<Self, Incomplete> {
        check(tree.arenas(), tree.root_id()).map(|()| Self(tree))
    }
}

impl Deref for CompleteTree<'_> {
    type Target = FileTree;

    fn deref(&self) -> &FileTree {
        self.0
    }
}

impl CompleteTree<'_> {
    pub fn present<T>(&self, part: Result<T, Missing>) -> T {
        part.unwrap_or_else(|_| unreachable!("a `CompleteTree` holds no `Missing`"))
    }

    pub fn absent(&self, _bogus: Id<Bogus>) -> ! {
        unreachable!("a `CompleteTree` holds no `Bogus`")
    }
}

pub fn check(arenas: &Arenas, root: AnyNodeId) -> Result<(), Incomplete> {
    struct Completeness {
        current: AnyNodeId,
        found: Option<Incomplete>,
        pending: Vec<AnyNodeId>,
    }
    impl Visitor for Completeness {
        fn node(&mut self, _field: &'static str, id: AnyNodeId) {
            if id.kind() == NodeKind::Bogus {
                self.found = Some(Incomplete { node: self.current });
            } else {
                self.pending.push(id);
            }
        }
        fn token(&mut self, _field: &'static str, _token: TokenIdx) {}
        fn range(&mut self, _field: &'static str, _range: TokenRange) {}
        fn missing(&mut self, _field: &'static str, _missing: Missing) {
            self.found = Some(Incomplete { node: self.current });
        }
    }
    if root.kind() == NodeKind::Bogus {
        return Err(Incomplete { node: root });
    }
    let mut walk = Completeness {
        current: root,
        found: None,
        pending: vec![root],
    };
    while let Some(id) = walk.pending.pop() {
        walk.current = id;
        arenas.walk_node(id, &mut walk);
        if let Some(incomplete) = walk.found {
            return Err(incomplete);
        }
    }
    Ok(())
}
