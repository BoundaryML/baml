use std::collections::BTreeSet;

use baml_base::Name;
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{DefaultCompilerHead, Ty};

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct FunctionThrowFacts<N: Clone + Ord = DefaultCompilerHead> {
    pub key: Name,
    pub direct: BTreeSet<Ty<N>>,
    pub call_edges: BTreeSet<Name>,
    pub has_declared_contract: bool,
}

impl<N: Clone + Ord> FunctionThrowFacts<N> {
    pub fn try_map_heads<M: Clone + Ord, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<FunctionThrowFacts<M>, E> {
        Ok(FunctionThrowFacts {
            key: self.key.clone(),
            direct: self
                .direct
                .iter()
                .map(|ty| ty.try_map_heads(f))
                .collect::<Result<BTreeSet<_>, E>>()?,
            call_edges: self.call_edges.clone(),
            has_declared_contract: self.has_declared_contract,
        })
    }
}
