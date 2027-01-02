/// One variant of an enum.
class Value {
    name: string,
    _owner_ty: root.Type?,
    _index: int,

    /// This variant's `///` documentation comment, or `null` if none was written.
    //rust:allow_object_writes
    rust function docstring(self) -> string? throws never

    /// True iff this variant carries a tag of class `T`. Allocates nothing.
    //rust:allow_object_writes
    rust function has_tag<T extends root.VariantTag>(self) -> bool throws never

    //rust:allow_object_writes
    rust function _tag_builder<T extends root.VariantTag>(self) -> (() -> T throws never)?
        throws never

    //rust:allow_object_writes
    rust function _tag_builders(self) -> (() -> root.VariantTag throws never)[] throws never

    /// Returns a fresh instance of tag `T` attached to this variant, or `null`.
    function tag<T extends root.VariantTag>(self) -> T? throws never {
        own build = self._tag_builder<T>();
        if (build == null) {
            return null;
        }
        build()
    }

    /// Returns fresh instances of all tags attached to this variant, in declaration order.
    function tags(self) -> root.VariantTag[] throws never {
        own builders = self._tag_builders();
        own out: root.VariantTag[] = [];
        for (own i = 0; i < builders.length(); i += 1) {
            out.push(builders[i]());
        }
        out
    }
}
