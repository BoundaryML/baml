use std::{cell::RefCell, sync::OnceLock};

pub use btel_core::cas::CasId;
pub(crate) use btel_core::cas::hash::{Absorb, Digest, Hasher};
use btel_core::cas::{
    self,
    encode::{DefinitionIdentity, encode_type, infallible},
    hash::start,
};
use num_bigint::BigInt;
use xxhash_rust::xxh3::Xxh3;

use super::{BexStr, OwnedType, describe::Segments, tags::HashDomain};

pub(crate) trait HashSink: Absorb {
    fn declaration(&mut self, identity: DefinitionIdentity<'_, Segments<'_>>);
}
impl HashSink for Hasher {
    fn declaration(&mut self, identity: DefinitionIdentity<'_, Segments<'_>>) {
        infallible(identity.write(&mut Absorbing(self)));
    }
}

struct Absorbing<'h, H>(&'h mut H);
impl<H: Absorb> cas::encode::Sink for Absorbing<'_, H> {
    type Error = std::convert::Infallible;
    #[inline]
    fn put(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.0.absorb(bytes);
        Ok(())
    }
}

pub(crate) struct BlobHasher<'a> {
    input: &'a mut Vec<u8>,
    stream: Option<Box<Xxh3>>,
}
impl<'a> BlobHasher<'a> {
    pub(crate) fn new(input: &'a mut Vec<u8>) -> Self {
        input.clear();
        start(input, HashDomain::Blob, cas::VERSION);
        Self {
            input,
            stream: None,
        }
    }
    pub(crate) fn finish(self) -> Digest {
        let digest = match self.stream {
            None => xxhash_rust::xxh3::xxh3_128(self.input),
            Some(mut stream) => {
                stream.update(self.input);
                stream.digest128()
            }
        };
        Digest(digest.to_le_bytes())
    }
    #[cold]
    #[inline(never)]
    fn spill(&mut self, bytes: &[u8]) {
        let stream = self.stream.get_or_insert_with(|| Box::new(Xxh3::new()));
        stream.update(self.input);
        self.input.clear();
        stream.update(bytes);
    }
}
impl Absorb for BlobHasher<'_> {
    #[inline]
    fn absorb(&mut self, bytes: &[u8]) {
        if bytes.len() > btel_settings::snapshot::GATHERED_HASH_BYTES - self.input.len() {
            self.spill(bytes);
        } else {
            self.input.extend_from_slice(bytes);
        }
    }
}
impl HashSink for BlobHasher<'_> {
    #[inline]
    fn declaration(&mut self, identity: DefinitionIdentity<'_, Segments<'_>>) {
        infallible(identity.write(&mut *self.input));
        if self.input.len() > btel_settings::snapshot::GATHERED_HASH_BYTES {
            self.spill(&[]);
        }
    }
}
pub(crate) fn string(s: &BexStr) -> Digest {
    Digest(s.content_hash().to_le_bytes())
}
pub(crate) fn no_bytes() -> Digest {
    Hasher::new(HashDomain::Uint8Array).finish()
}
pub(crate) fn bigint(n: &BigInt) -> Digest {
    cas::hash::bigint(
        super::tags::bigint_sign(n.sign()),
        n.bits(),
        n.iter_u64_digits(),
    )
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct TypeLeaf {
    pub(crate) digest: Digest,
    pub(crate) encoded_len: u32,
}
pub(crate) fn ty(ty: &OwnedType) -> TypeLeaf {
    use baml_type::RecordedTy as T;
    static CONSTANT: [OnceLock<TypeLeaf>; 13] = [const { OnceLock::new() }; 13];
    let constant = match ty {
        T::Int => 0,
        T::Bigint => 1,
        T::Float => 2,
        T::String => 3,
        T::Bool => 4,
        T::Null => 5,
        T::Uint8Array => 6,
        T::Type => 8,
        T::Resource => 9,
        T::PromptAst => 10,
        T::Unknown => 11,
        T::Never => 12,
        T::Media(_)
        | T::Literal(..)
        | T::Class(..)
        | T::Interface(..)
        | T::Enum(_)
        | T::EnumVariant(..)
        | T::List(_)
        | T::Tuple(_)
        | T::Map { .. }
        | T::Union(_)
        | T::Function { .. }
        | T::Future(..)
        | T::TypeAlias(_) => return encoded(ty),
    };
    *CONSTANT[constant].get_or_init(|| encoded(ty))
}

thread_local! {
    static TYPE_INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn encoded(ty: &OwnedType) -> TypeLeaf {
    TYPE_INPUT.with_borrow_mut(|input| {
        input.clear();
        start(input, HashDomain::Type, cas::VERSION);
        let at = input.len();
        infallible(encode_type(crate::describe::Value(ty), input));
        TypeLeaf {
            digest: cas::hash::digest(input),
            encoded_len: u32::try_from(input.len() - at).expect("type description exceeds u32"),
        }
    })
}

#[cfg(test)]
mod tests {
    use btel_settings::snapshot::GATHERED_HASH_BYTES;

    use super::*;

    #[test]
    fn a_blob_hasher_past_its_bound_digests_as_one_stream() {
        let piece = |n: usize, seed: u8| -> Vec<u8> {
            (0..n)
                .map(|at| at.to_le_bytes()[0].wrapping_mul(31) ^ seed)
                .collect()
        };
        let pieces = [
            vec![piece(5, 1); GATHERED_HASH_BYTES / 5 + 3],
            vec![piece(GATHERED_HASH_BYTES - 11, 2)],
            vec![piece(3 * GATHERED_HASH_BYTES + 7, 3)],
            vec![piece(1, 4); 1000],
        ]
        .concat();
        let mut input = Vec::new();
        let mut gathered = BlobHasher::new(&mut input);
        let mut streamed = Hasher::versioned(HashDomain::Blob, cas::VERSION);
        let mut whole = Vec::new();
        start(&mut whole, HashDomain::Blob, cas::VERSION);
        for piece in &pieces {
            gathered.absorb(piece);
            streamed.absorb(piece);
            whole.extend_from_slice(piece);
            assert!(gathered.input.len() <= GATHERED_HASH_BYTES);
        }
        let long = "n".repeat(GATHERED_HASH_BYTES);
        for name in [long.as_str(), "Person"] {
            let name = baml_type::DeclarationName::Anonymous(baml_type::Name::new(name));
            let identity = || DefinitionIdentity::Tagged(7, crate::describe::name(&name));
            HashSink::declaration(&mut gathered, identity());
            HashSink::declaration(&mut streamed, identity());
            infallible(identity().write(&mut whole));
            assert!(gathered.input.len() <= GATHERED_HASH_BYTES);
        }
        assert!(gathered.stream.is_some(), "the input passed the bound");
        let streamed = streamed.finish();
        assert_eq!(gathered.finish(), streamed);
        assert_eq!(
            streamed,
            Digest(xxhash_rust::xxh3::xxh3_128(&whole).to_le_bytes())
        );
    }

    #[test]
    fn a_small_blob_hasher_digests_in_one_call() {
        let mut input = Vec::new();
        let mut gathered = BlobHasher::new(&mut input);
        let mut streamed = Hasher::versioned(HashDomain::Blob, cas::VERSION);
        for n in 0..100_u64 {
            gathered.number(n);
            streamed.number(n);
        }
        assert!(gathered.stream.is_none());
        assert_eq!(gathered.finish(), streamed.finish());
    }

    #[test]
    fn a_definition_id_does_not_depend_on_the_blob_version() {
        let digest = |domain, version| {
            let mut h = Hasher::versioned(domain, version);
            h.absorb(b"the same content");
            h.finish()
        };
        let definition = digest(HashDomain::Definitions, cas::VERSION);
        assert_eq!(definition, digest(HashDomain::Definitions, 4));
        assert_eq!(
            definition,
            digest(HashDomain::Definitions, cas::VERSION + 1)
        );
        assert_ne!(definition, digest(HashDomain::Blob, cas::VERSION));
        assert_ne!(
            digest(HashDomain::Blob, 4),
            digest(HashDomain::Blob, cas::VERSION)
        );
    }
}
