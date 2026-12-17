// What does and does not get `baml.Cleanup` finalizer semantics: generic
// implementors are finalized like concrete ones; a `cleanup` method that is not
// the `baml.Cleanup` implementation (inherent, or from an unrelated interface)
// is an ordinary method with no run-once latch and no GC finalization; and
// reflection sees `baml.Cleanup` but refuses to build run-time witnesses for it.

class GenericCleanupRes<T> {
    log: string[],
    value: T,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push(`generic:${self.value}`);
        }
    }
}

function abandon_generic_cleanup_res(log: string[]) -> void throws never {
    let _g = GenericCleanupRes<int> { log: log, value: 42 };
}

function generic_cleanup_gc_main() -> string[] {
    let log: string[] = [];
    abandon_generic_cleanup_res(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log
}

test "a generic class's finalizer runs once on GC" {
    assert.equal(generic_cleanup_gc_main(), ["generic:42"])
}

// --- Unrelated `cleanup` methods --------------------------------------------

class ManualCleaner {
    count: int,

    function cleanup(self, force: bool) -> string {
        self.count = self.count + 1;
        if (force) { `forced:${self.count}` } else { `soft:${self.count}` }
    }
}

class BareCleanup {
    log: string[],

    function cleanup(self) -> void {
        self.log.push("bare");
    }
}

interface CustomCleaner {
    function cleanup(self) -> void throws never;
}

class CustomCleanerImpl {
    log: string[],

    implements CustomCleaner {
        function cleanup(self) -> void throws never {
            self.log.push("custom");
        }
    }
}

class InherentAndFinalizer {
    log: string[],

    function cleanup(self, force: bool) -> string {
        self.log.push(if (force) { "inherent:force" } else { "inherent:soft" });
        "ok"
    }

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push("finalizer");
        }
    }
}

test "an inherent cleanup with parameters runs on every call" {
    let m = ManualCleaner { count: 0 };
    assert.equal(m.cleanup(true), "forced:1");
    assert.equal(m.cleanup(false), "soft:2")
}

test "an inherent cleanup(self) has no run-once latch" {
    let bare = BareCleanup { log: [] };
    bare.cleanup();
    bare.cleanup();
    assert.equal(bare.log, ["bare", "bare"])
}

test "a cleanup(self) from an unrelated interface has no run-once latch" {
    let custom = CustomCleanerImpl { log: [] };
    custom.cleanup();
    custom.cleanup();
    assert.equal(custom.log, ["custom", "custom"])
}

function abandon_non_finalizers(log: string[]) -> void throws never {
    let _b = BareCleanup { log: log };
    let _c = CustomCleanerImpl { log: log };
}

function non_finalizers_gc_main() -> string[] {
    let log: string[] = [];
    abandon_non_finalizers(log);
    baml.sys.collect_garbage();
    log
}

test "GC does not run a cleanup that is not the baml.Cleanup implementation" {
    assert.equal(non_finalizers_gc_main(), [])
}

test "an inherent cleanup beside baml.Cleanup runs on every call" {
    let both = InherentAndFinalizer { log: [] };
    both.cleanup(true);
    both.cleanup(false);
    assert.equal(both.log, ["inherent:force", "inherent:soft"])
}

function abandon_inherent_and_finalizer(log: string[]) -> void throws never {
    let _both = InherentAndFinalizer { log: log };
}

function inherent_and_finalizer_gc_main() -> string[] {
    let log: string[] = [];
    abandon_inherent_and_finalizer(log);
    baml.sys.collect_garbage();
    log
}

test "GC runs only the baml.Cleanup finalizer beside an inherent cleanup" {
    assert.equal(inherent_and_finalizer_gc_main(), ["finalizer"])
}

// --- Reflection -------------------------------------------------------------

class PlainNoCleanup {
    x: int,
}

interface SubCleanup requires baml.Cleanup {}

test "a class implementing baml.Cleanup reflects as implementing it" {
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    assert.is_true(reflect.Type.of<CleanupResource>().implements(cleanup_ty))
}

test "a plain class does not implement baml.Cleanup" {
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    assert.is_true(!reflect.Type.of<PlainNoCleanup>().implements(cleanup_ty))
}

test "an inherent cleanup method does not implement baml.Cleanup" {
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    assert.is_true(!reflect.Type.of<ManualCleaner>().implements(cleanup_ty))
}

test "baml.sys.Subprocess implements baml.Cleanup" {
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    assert.is_true(reflect.Type.of<baml.sys.Subprocess>().implements(cleanup_ty))
}

test "ai.stream.Stream implements baml.Cleanup" {
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    assert.is_true(reflect.Type.of<ai.stream.Stream<string>>().implements(cleanup_ty))
}

// `baml.Cleanup` is `in_class_only`, so no run-time witness may be created for
// it or for a dynamic class whose interface requires it.
function cleanup_witness_error() -> string {
    {
        let _ = reflect.Interface.implementation<baml.Cleanup>();
        "unexpected_ok"
    } catch (e) {
        let err: reflect.errors.CompilationError => err.message,
    }
}

test "reflection refuses a run-time baml.Cleanup witness" {
    assert.contains(cleanup_witness_error(), "in_class_only")
}

function sub_cleanup_extends_error() -> string {
    {
        let _ = reflect.Class.extends<SubCleanup>("DynamicCleanup", {});
        "unexpected_ok"
    } catch (e) {
        let err: reflect.errors.CompilationError => err.message,
    }
}

test "reflection refuses a dynamic class for an interface requiring baml.Cleanup" {
    assert.contains(sub_cleanup_extends_error(), "in_class_only")
}
