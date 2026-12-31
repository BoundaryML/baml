// Every explicit dispatch form of `baml.Drop.drop` (call or method
// value; direct, optional, deferred, nested, UFCS, interface-qualified,
// `as`-qualified, generic, dynamic, inside `drop` itself, and on a
// receiver whose type arguments are still being inferred) is E0195, one per
// form and nothing else. An inherent `drop` method on a class that also
// implements `baml.Drop` (`b.drop(true)`) stays callable.

interface Tag {}
class Item { implements Tag {} }
class R {
    implements baml.Drop { function drop(self) -> void throws never {} }
}
class Holder { r: R }
class Both {
    function drop(self, force: bool) -> void {}
    implements baml.Drop { function drop(self) -> void throws never {} }
}
class SelfDrop {
    implements baml.Drop {
        function drop(self) -> void throws never { self.drop(); }
    }
}
class Box<T extends Tag> {
    items: T[],
    implements baml.Drop {
        function drop(self) -> void throws never {}
    }
}

function f_direct(r: R) -> void { r.drop(); }
function f_optional(r: R?) -> void { r?.drop(); }
function f_defer(r: R) -> void { defer { r.drop(); } }
function f_bound_val(r: R) -> () -> void throws never { r.drop }
function f_nested_bound_val(h: Holder) -> () -> void throws never { h.r.drop }
function f_ufcs_call(r: R) -> void { R.drop(r); }
function f_ufcs_val() -> (R) -> void throws never { R.drop }
function f_iface_call(r: R) -> void { baml.Drop.drop(r); }
function f_iface_val() -> (R) -> void throws never { baml.Drop.drop }
function f_qual_call(r: R) -> void { (R as baml.Drop).drop(r); }
function f_qual_val() -> (R) -> void throws never { (R as baml.Drop).drop }
function f_generic_call<T extends baml.Drop>(x: T) -> void throws never { x.drop(); }
function f_generic_val<T extends baml.Drop>(x: T) -> () -> void throws never { x.drop }
function f_dyn_call(x: baml.Drop) -> void throws never { x.drop(); }
function f_dyn_val(x: baml.Drop) -> () -> void throws never { x.drop }
function f_both_qual(b: Both) -> void {
    b.drop(true);
    (Both as baml.Drop).drop(b);
}
function f_infer_var_generic() -> void {
    own b = Box { items: [] };
    b.drop();
    b.items.push(Item {});
}
