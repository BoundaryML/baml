//baml:trust_me_bro
function deep_copy<T>(value: T) -> T throws never {
    `
        bb0: {
            _0 = heap.deep_copy(copy _1);
            return;
        }
    `
}

interface Concrete {
    function type() -> reflect.Type throws never {
        reflect.Type.of<Self>()
    }
}

implement<T> Concrete for T {}

//baml:in_class_only
interface Cleanup {
    function cleanup(self) -> void throws never;
}

class TaggedString {
    parts: string[],
    values: unknown[],
}
