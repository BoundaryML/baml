// Every explicit dispatch form of `baml.Cleanup.cleanup` (call or method
// value; direct, optional, deferred, nested, UFCS, interface-qualified,
// `as`-qualified, generic, dynamic, inside `cleanup` itself, and on a
// receiver whose type arguments are still being inferred) is E0195, one per
// form and nothing else. An inherent `cleanup` method on a class that also
// implements `baml.Cleanup` (`b.cleanup(true)`) stays callable.

interface Tag {}
class Item { implements Tag {} }
class R {
    implements baml.Cleanup { function cleanup(self) -> void throws never {} }
}
class Holder { r: R }
class Both {
    function cleanup(self, force: bool) -> void {}
    implements baml.Cleanup { function cleanup(self) -> void throws never {} }
}
class SelfCleanup {
    implements baml.Cleanup {
        function cleanup(self) -> void throws never { self.cleanup(); }
    }
}
class Box<T extends Tag> {
    items: T[],
    implements baml.Cleanup {
        function cleanup(self) -> void throws never {}
    }
}

function f_direct(r: R) -> void { r.cleanup(); }
function f_optional(r: R?) -> void { r?.cleanup(); }
function f_defer(r: R) -> void { defer { r.cleanup(); } }
function f_bound_val(r: R) -> () -> void throws never { r.cleanup }
function f_nested_bound_val(h: Holder) -> () -> void throws never { h.r.cleanup }
function f_ufcs_call(r: R) -> void { R.cleanup(r); }
function f_ufcs_val() -> (R) -> void throws never { R.cleanup }
function f_iface_call(r: R) -> void { baml.Cleanup.cleanup(r); }
function f_iface_val() -> (R) -> void throws never { baml.Cleanup.cleanup }
function f_qual_call(r: R) -> void { (R as baml.Cleanup).cleanup(r); }
function f_qual_val() -> (R) -> void throws never { (R as baml.Cleanup).cleanup }
function f_generic_call<T extends baml.Cleanup>(x: T) -> void throws never { x.cleanup(); }
function f_generic_val<T extends baml.Cleanup>(x: T) -> () -> void throws never { x.cleanup }
function f_dyn_call(x: baml.Cleanup) -> void throws never { x.cleanup(); }
function f_dyn_val(x: baml.Cleanup) -> () -> void throws never { x.cleanup }
function f_both_qual(b: Both) -> void {
    b.cleanup(true);
    (Both as baml.Cleanup).cleanup(b);
}
function f_infer_var_generic() -> void {
    let b = Box { items: [] };
    b.cleanup();
    b.items.push(Item {});
}
