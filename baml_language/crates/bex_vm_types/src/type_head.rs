use baml_type::typetag::TypeTag;

use crate::{HeapPtr, ObjectIndex};

#[derive(Clone, Copy, Debug)]
pub struct TypeHead {
    ptr: HeapPtr,
    tag: TypeTag,
}

impl TypeHead {
    #[must_use]
    pub fn new(ptr: HeapPtr, tag: TypeTag) -> Self {
        debug_assert!(
            tag.is_head(),
            "a type head must carry a declared head's tag, not a primitive",
        );
        Self { ptr, tag }
    }

    #[must_use]
    pub fn unresolved(tag: TypeTag) -> Self {
        debug_assert!(
            tag.is_head(),
            "a type head must carry a declared head's tag, not a primitive",
        );
        Self {
            ptr: HeapPtr::null(),
            tag,
        }
    }

    #[must_use]
    pub fn unresolved_operand(operand: ObjectIndex) -> Self {
        Self {
            ptr: HeapPtr::null(),
            tag: TypeTag::from_i64(
                i64::try_from(operand.raw()).expect("an object operand fits a type tag"),
            ),
        }
    }

    #[must_use]
    pub fn operand(self) -> ObjectIndex {
        self.try_operand()
            .expect("a unit head carries an object operand")
    }

    #[must_use]
    pub fn try_operand(self) -> Option<ObjectIndex> {
        if self.is_resolved() {
            return None;
        }
        usize::try_from(self.tag.as_i64())
            .ok()
            .map(ObjectIndex::from_raw)
    }

    #[must_use]
    pub fn declared_name(self) -> Option<baml_type::TypeName> {
        if !self.is_resolved() {
            return None;
        }
        #[expect(
            unsafe_code,
            reason = "recovering a head's name requires reading its declaration"
        )]
        let object = unsafe { self.ptr.get() };
        object.declaration_name()
    }

    pub fn to_name(&self) -> Result<baml_type::TypeName, crate::UnnameableHead> {
        self.declared_name().ok_or(crate::UnnameableHead(self.tag))
    }

    #[must_use]
    pub fn tagged_name(self) -> Option<baml_type::TaggedTypeName> {
        if !self.is_resolved() {
            return None;
        }
        #[expect(
            unsafe_code,
            reason = "reading a head's declaration to carry its name off the heap"
        )]
        let object = unsafe { self.ptr.get() };
        let name = match object {
            crate::Object::Class(class) => class.name(),
            crate::Object::Enum(enm) => enm.name(),
            crate::Object::Interface(iface) => iface.name(),
            crate::Object::TypeAlias(alias) => alias.name(),
            _ => return None,
        };
        Some(baml_type::TaggedTypeName::new(self.tag, name))
    }

    pub fn to_tagged_name(&self) -> Result<baml_type::TaggedTypeName, crate::UnnameableHead> {
        self.tagged_name().ok_or(crate::UnnameableHead(self.tag))
    }

    pub fn to_annotation_head<L>(&self) -> Result<baml_type::WireHead<L>, crate::UnnameableHead> {
        if !self.is_resolved() {
            return Err(crate::UnnameableHead(self.tag));
        }
        #[expect(
            unsafe_code,
            reason = "recovering a head's name requires reading its declaration"
        )]
        let object = unsafe { self.ptr.get() };
        let name = match object {
            crate::Object::Class(class) => class.name(),
            crate::Object::Enum(enm) => enm.name(),
            crate::Object::Interface(iface) => iface.name(),
            crate::Object::TypeAlias(alias) => alias.name(),
            _ => return Err(crate::UnnameableHead(self.tag)),
        };
        Ok(match name.declared() {
            Some(declared) if !self.tag.is_dynamic() => {
                baml_type::WireHead::Static(declared.clone())
            }
            Some(_) | None => baml_type::WireHead::Anonymous(name.display_name()),
        })
    }

    #[must_use]
    pub fn is_resolved(self) -> bool {
        !self.ptr.as_ptr().is_null()
    }

    pub fn resolve(&mut self, definition: HeapPtr) {
        debug_assert!(
            !self.is_resolved(),
            "a head is resolved once; re-resolving means two loader paths reached it",
        );
        self.ptr = definition;
    }

    #[must_use]
    pub fn ptr(self) -> HeapPtr {
        self.ptr
    }

    #[must_use]
    pub fn tag(self) -> TypeTag {
        self.tag
    }

    pub fn visit_root(&mut self, visitor: &mut dyn crate::RootVisitor) {
        if self.is_resolved() {
            visitor.visit(&mut self.ptr);
        }
    }

    pub fn visit_root_weak(&mut self, visitor: &mut dyn crate::RootVisitor) -> bool {
        !self.is_resolved() || visitor.visit_weak(&mut self.ptr)
    }

    pub fn forward_to(&mut self, moved: HeapPtr) {
        debug_assert!(
            self.is_resolved(),
            "forwarding an unresolved head: the collector reached a head the loader never bound",
        );
        self.ptr = moved;
    }
}

impl baml_type::HeadDisplay for TypeHead {
    fn head_display_name(&self) -> String {
        if !self.is_resolved() {
            return format!("<unresolved type #{}>", self.tag.as_i64());
        }
        #[expect(
            unsafe_code,
            reason = "naming a head requires reading the declaration it points at"
        )]
        let object = unsafe { self.ptr.get() };
        match object {
            crate::Object::Class(class) => class.name().display_name().to_string(),
            crate::Object::Enum(enm) => enm.name().display_name().to_string(),
            crate::Object::Interface(iface) => iface.name().display_name().to_string(),
            crate::Object::TypeAlias(alias) => alias.name().display_name().to_string(),
            _ => format!("<type #{}>", self.tag.as_i64()),
        }
    }
}

impl PartialEq for TypeHead {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag
    }
}

impl Eq for TypeHead {}

impl PartialOrd for TypeHead {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TypeHead {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.tag.cmp(&other.tag)
    }
}

impl std::hash::Hash for TypeHead {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.tag.hash(state);
    }
}

impl borsh::BorshSerialize for TypeHead {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        self.tag.serialize(writer)
    }
}

impl borsh::BorshDeserialize for TypeHead {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        Ok(Self {
            ptr: HeapPtr::null(),
            tag: TypeTag::deserialize_reader(reader)?,
        })
    }
}

#[cfg(test)]
#[expect(
    unsafe_code,
    reason = "a head must be built from a real pointer to exercise its relations; \
              these point at stack slots that outlive them and are never dereferenced"
)]
mod tests {
    use super::*;

    fn ptr_to(slot: &mut crate::Object) -> HeapPtr {
        let raw = std::ptr::from_mut(slot);
        #[cfg(not(feature = "heap_debug"))]
        unsafe {
            HeapPtr::from_ptr(raw)
        }
        #[cfg(feature = "heap_debug")]
        unsafe {
            HeapPtr::from_ptr(raw, 0)
        }
    }

    fn head(slot: &mut crate::Object, tag: i64) -> TypeHead {
        TypeHead::new(ptr_to(slot), TypeTag::from_i64(tag))
    }

    fn slot() -> crate::Object {
        crate::Object::String(bex_str::BexStr::empty())
    }

    #[test]
    fn identity_is_the_tag_not_the_address() {
        let (mut a, mut b) = (slot(), slot());
        let first = head(&mut a, 100);
        let second = head(&mut b, 101);

        assert_ne!(first, second);
        assert!(first < second);

        let same_tag_elsewhere = head(&mut b, 100);
        assert_eq!(first, same_tag_elsewhere);
        assert_eq!(first.cmp(&same_tag_elsewhere), std::cmp::Ordering::Equal);

        for (x, y) in [(first, second), (first, same_tag_elsewhere)] {
            assert_eq!(
                x.cmp(&y) == std::cmp::Ordering::Equal,
                x == y,
                "cmp must report Equal exactly when eq does",
            );
        }
    }

    #[test]
    fn forwarding_leaves_identity_untouched() {
        use std::{
            collections::hash_map::DefaultHasher,
            hash::{Hash, Hasher},
        };

        let hash_of = |h: &TypeHead| {
            let mut hasher = DefaultHasher::new();
            h.hash(&mut hasher);
            hasher.finish()
        };

        let (mut from_space, mut to_space, mut other) = (slot(), slot(), slot());
        let before = head(&mut from_space, 500);
        let ordering_peer = head(&mut other, 900);
        let (hash_before, was_less) = (hash_of(&before), before < ordering_peer);

        let mut after = before;
        after.forward_to(ptr_to(&mut to_space));

        assert_eq!(after, before, "a moved head is still the same head");
        assert_eq!(after.tag(), before.tag());
        assert_eq!(hash_of(&after), hash_before, "hash must survive a move");
        assert_eq!(after < ordering_peer, was_less, "order must survive a move");
        assert_ne!(
            after.ptr(),
            before.ptr(),
            "only the access path changed, and it is not identity",
        );
    }

    #[test]
    fn serialization_keeps_identity_and_drops_the_cache() {
        use borsh::BorshDeserialize;

        let mut definition = slot();
        let tag = TypeTag::of_static_index(7);
        let resolved = TypeHead::new(ptr_to(&mut definition), tag);
        assert!(resolved.is_resolved());

        let decoded = TypeHead::try_from_slice(&borsh::to_vec(&resolved).expect("serialize"))
            .expect("decode");
        assert_eq!(decoded, resolved, "a decoded head is the same head");
        assert!(!decoded.is_resolved(), "the pointer cache does not travel");

        let mut loaded = TypeHead::unresolved(tag);
        assert_eq!(loaded, resolved);
        loaded.resolve(ptr_to(&mut definition));
        assert_eq!(loaded, resolved);
        assert!(loaded.is_resolved());
    }

    #[test]
    fn a_unit_head_is_a_declaration_operand() {
        use borsh::BorshDeserialize;

        let operand = ObjectIndex::from_raw(3);
        let head = TypeHead::unresolved_operand(operand);
        assert!(!head.is_resolved());
        assert_eq!(head.operand(), operand);

        let decoded =
            TypeHead::try_from_slice(&borsh::to_vec(&head).expect("serialize")).expect("decode");
        assert_eq!(decoded.operand(), operand, "the operand travels as itself");

        assert_eq!(head, TypeHead::unresolved_operand(operand));
        assert_ne!(head, TypeHead::unresolved_operand(ObjectIndex::from_raw(4)));

        assert_eq!(head.try_operand(), Some(operand));
        let negative =
            TypeHead::try_from_slice(&borsh::to_vec(&TypeTag::from_i64(-7)).expect("serialize"))
                .expect("decode");
        assert_eq!(negative.try_operand(), None);
    }

    #[test]
    fn a_heap_headed_type_renders_through_its_declaration() {
        use baml_type::RealizedTy;

        let mut package = crate::Object::Package(Box::new(crate::types::Package::empty(
            baml_base::Name::new("demo"),
        )));
        let mut declaration = crate::Object::Class(Box::new(crate::types::Class {
            path: crate::types::LocalName::new(vec![], baml_base::Name::new("Person")),
            body: crate::ClassBody::Fields(vec![]),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: TypeTag::of_static_index(0),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: crate::types::Owner::Package(ptr_to(&mut package)),
            telemetry_definition: crate::DefinitionCell::default(),
            redact: false,
        }));

        let mut head = TypeHead::unresolved(TypeTag::of_static_index(0));
        let unresolved: RealizedTy<TypeHead> = RealizedTy::Class(head, Box::new([]));
        assert_eq!(
            unresolved.to_string(),
            format!("<unresolved type #{}>", head.tag().as_i64()),
        );

        head.resolve(ptr_to(&mut declaration));
        let ty: RealizedTy<TypeHead> =
            RealizedTy::List(Box::new(RealizedTy::Class(head, Box::new([]))));
        assert_eq!(ty.to_string(), "demo.Person[]");
    }

    #[test]
    fn an_anonymous_declaration_has_no_qualified_name() {
        use baml_type::RealizedTy;

        let type_tag = TypeTag::fresh_dynamic();
        let mut declaration = crate::Object::Class(Box::new(crate::types::Class {
            path: crate::types::LocalName::new(vec![], baml_base::Name::new("Widget")),
            body: crate::ClassBody::Fields(vec![]),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag,
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: crate::types::Owner::anonymous(),
            telemetry_definition: crate::DefinitionCell::default(),
            redact: false,
        }));
        let head = TypeHead::new(ptr_to(&mut declaration), type_tag);

        assert_eq!(head.declared_name(), None);
        assert!(head.to_name().is_err());
        assert!(matches!(
            head.to_annotation_head::<std::convert::Infallible>(),
            Ok(baml_type::WireHead::Anonymous(label)) if label.as_str() == "Widget"
        ));

        let ty: RealizedTy<TypeHead> = RealizedTy::Class(head, Box::new([]));
        assert_eq!(ty.to_string(), "Widget");
    }

    #[test]
    fn dynamic_tags_never_collide_with_static_ones() {
        let dynamic = TypeTag::fresh_dynamic();
        assert!(dynamic.is_dynamic() && dynamic.is_head());
        let last_static = TypeTag::of_static_index((1 << 47) - 1);
        assert!(!last_static.is_dynamic() && last_static.is_head());
        assert_eq!(last_static.static_index(), Some((1 << 47) - 1));
        assert_eq!(dynamic.static_index(), None);
        assert!(dynamic.as_i64() > last_static.as_i64());
        assert_ne!(TypeTag::fresh_dynamic(), dynamic, "tags are never reused");

        for primitive in [
            baml_type::typetag::INT,
            baml_type::typetag::STRING,
            baml_type::typetag::UNKNOWN,
        ] {
            assert!(!TypeTag::from_i64(primitive).is_head());
        }
    }

    #[test]
    fn family_instantiates_at_a_heap_head() {
        use baml_type::RealizedTy;

        let mut definition = slot();
        let head = TypeHead::new(ptr_to(&mut definition), TypeTag::of_static_index(11));

        let ty: RealizedTy<TypeHead> =
            RealizedTy::List(Box::new(RealizedTy::Class(head, Box::new([]))));

        let mut seen = Vec::new();
        ty.visit_heads(&mut |h| seen.push(*h));
        assert_eq!(seen, vec![head]);

        let widened = baml_type::Ty::from(&ty);
        let mut seen_wide = Vec::new();
        widened.visit_heads(&mut |h| seen_wide.push(*h));
        assert_eq!(seen_wide, vec![head]);
    }
}

#[cfg(test)]
mod head_trait {
    #[test]
    fn type_head_is_a_head() {
        fn assert_head<H: baml_type::Head>() {}
        assert_head::<super::TypeHead>();
    }
}
