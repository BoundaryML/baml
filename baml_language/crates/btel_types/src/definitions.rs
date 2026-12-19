use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU64, Ordering},
};

pub struct DefinitionBlob {
    id: [u8; 16],
    carried_by: AtomicU64,
    bytes: Box<[u8]>,
    children: Box<[Arc<DefinitionBlob>]>,
}

impl DefinitionBlob {
    pub fn new(id: [u8; 16], bytes: Box<[u8]>, children: Box<[Arc<DefinitionBlob>]>) -> Self {
        Self {
            id,
            carried_by: AtomicU64::new(0),
            bytes,
            children,
        }
    }
    #[inline]
    pub fn carried_by(&self, stream: u64) -> bool {
        self.carried_by.load(Ordering::Relaxed) == stream
    }
    pub fn mark_carried(&self, stream: u64) {
        self.carried_by.store(stream, Ordering::Relaxed);
    }
    pub fn id(&self) -> [u8; 16] {
        self.id
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn children(&self) -> &[Arc<DefinitionBlob>] {
        &self.children
    }
}

impl Drop for DefinitionBlob {
    fn drop(&mut self) {
        let mut stack = std::mem::take(&mut self.children).into_vec();
        while let Some(child) = stack.pop() {
            if let Some(mut child) = Arc::into_inner(child) {
                stack.extend(std::mem::take(&mut child.children).into_vec());
            }
        }
    }
}

impl std::fmt::Debug for DefinitionBlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefinitionBlob")
            .field("id", &self.id)
            .field("carried_by", &self.carried_by)
            .field("len", &self.bytes.len())
            .field("children", &self.children.len())
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct Definition {
    pub group: Arc<DefinitionBlob>,
    pub member: u32,
}

#[derive(Default)]
pub struct DefinitionCell(OnceLock<Definition>);

impl DefinitionCell {
    #[inline]
    pub fn get(&self) -> Option<&Definition> {
        self.0.get()
    }
    pub fn set(&self, definition: Definition) -> &Definition {
        self.0.get_or_init(|| definition)
    }
}

impl Clone for DefinitionCell {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for DefinitionCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.get() {
            Some(definition) => f
                .debug_tuple("DefinitionCell")
                .field(&definition.group.id)
                .field(&definition.member)
                .finish(),
            None => f.write_str("DefinitionCell(None)"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_chain_of_groups_drops_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(|| {
                let mut head = Arc::new(DefinitionBlob::new([0; 16], Box::new([]), Box::new([])));
                for _ in 0..100_000 {
                    head = Arc::new(DefinitionBlob::new([0; 16], Box::new([]), Box::new([head])));
                }
                drop(head);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn blob(n: u8) -> Arc<DefinitionBlob> {
        Arc::new(DefinitionBlob::new([n; 16], Box::new([n]), Box::new([])))
    }

    #[test]
    fn a_cell_keeps_its_first_definition_and_a_clone_starts_empty() {
        let cell = DefinitionCell::default();
        assert!(cell.get().is_none());
        let first = cell.set(Definition {
            group: blob(1),
            member: 0,
        });
        assert_eq!(first.group.id(), [1; 16]);
        let kept = cell.set(Definition {
            group: blob(2),
            member: 3,
        });
        assert_eq!((kept.group.id(), kept.member), ([1; 16], 0));
        assert!(cell.clone().get().is_none());
    }
}
