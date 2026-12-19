interface Sortable {
    function sort(self) -> Self throws never;
}

implement<T extends root.ops.Compare> Sortable for T[] {
    function sort(self) -> Self throws never {
        if (root._is_primitive_array(self)) {
            root._rust_sort(self)
        } else {
            self.sort_by((a: T, b: T) -> root.ops.Ordering throws never { a.cmp(b) })
        }
    }
}

//baml:trust_me_bro
function _is_primitive_array<T extends root.ops.Compare>(arr: T[]) -> bool throws never {
    `
        bb0: {
            _0 = heap.array_is_primitive(copy _1);
            return;
        }
    `
}

//baml:dispatches cmp
//baml:trust_me_bro
function _rust_sort<A>(arr: A) -> A throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call array_primitive_sort(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}
