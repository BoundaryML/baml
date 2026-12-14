/// The native structural hashing implementation selected by `baml.ops.Equals`.
//baml:dispatches hash
//baml:trust_me_bro
function _hash_structural_default(value: unknown, state: unknown) -> void throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call hash_structural_default(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}
