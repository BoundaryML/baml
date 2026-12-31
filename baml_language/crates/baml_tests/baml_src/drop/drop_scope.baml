// What does and does not get `baml.Drop` finalizer semantics: generic
// implementors are finalized like concrete ones; a `drop` method that is not
// the `baml.Drop` implementation (inherent, or from an unrelated interface)
// is an ordinary method with no run-once latch and no GC finalization; and
// reflection sees `baml.Drop` but refuses to build run-time witnesses for it.

class GenericDropRes<T> {
    log: string[],
    value: T,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.push(`generic:${self.value}`);
        }
    }
}

function abandon_generic_drop_res(log: string[]) -> void throws never {
    own _g = GenericDropRes<int> { log: log, value: 42 };
}

function generic_drop_gc_main() -> string[] {
    own log: string[] = [];
    abandon_generic_drop_res(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log
}

test "a generic class's finalizer runs once on GC" {
    assert.equal(generic_drop_gc_main(), ["generic:42"])
}

// --- Unrelated `drop` methods --------------------------------------------

class ManualCleaner {
    count: int,

    function drop(self, force: bool) -> string {
        self.count = self.count + 1;
        if (force) { `forced:${self.count}` } else { `soft:${self.count}` }
    }
}

class BareDrop {
    log: string[],

    function drop(self) -> void {
        self.log.push("bare");
    }
}

interface CustomCleaner {
    function drop(self) -> void throws never;
}

class CustomCleanerImpl {
    log: string[],

    implements CustomCleaner {
        function drop(self) -> void throws never {
            self.log.push("custom");
        }
    }
}

class InherentAndFinalizer {
    log: string[],

    function drop(self, force: bool) -> string {
        self.log.push(if (force) { "inherent:force" } else { "inherent:soft" });
        "ok"
    }

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.push("finalizer");
        }
    }
}

test "an inherent drop with parameters runs on every call" {
    own m = ManualCleaner { count: 0 };
    assert.equal(m.drop(true), "forced:1");
    assert.equal(m.drop(false), "soft:2")
}

test "an inherent drop(self) has no run-once latch" {
    own bare = BareDrop { log: [] };
    bare.drop();
    bare.drop();
    assert.equal(bare.log, ["bare", "bare"])
}

test "a drop(self) from an unrelated interface has no run-once latch" {
    own custom = CustomCleanerImpl { log: [] };
    custom.drop();
    custom.drop();
    assert.equal(custom.log, ["custom", "custom"])
}

function abandon_non_finalizers(log: string[]) -> void throws never {
    own _b = BareDrop { log: log };
    own _c = CustomCleanerImpl { log: log };
}

function non_finalizers_gc_main() -> string[] {
    own log: string[] = [];
    abandon_non_finalizers(log);
    baml.sys.collect_garbage();
    log
}

test "GC does not run a drop that is not the baml.Drop implementation" {
    assert.equal(non_finalizers_gc_main(), [])
}

test "an inherent drop beside baml.Drop runs on every call" {
    own both = InherentAndFinalizer { log: [] };
    both.drop(true);
    both.drop(false);
    assert.equal(both.log, ["inherent:force", "inherent:soft"])
}

function abandon_inherent_and_finalizer(log: string[]) -> void throws never {
    own _both = InherentAndFinalizer { log: log };
}

function inherent_and_finalizer_gc_main() -> string[] {
    own log: string[] = [];
    abandon_inherent_and_finalizer(log);
    baml.sys.collect_garbage();
    log
}

test "GC runs only the baml.Drop finalizer beside an inherent drop" {
    assert.equal(inherent_and_finalizer_gc_main(), ["finalizer"])
}

// --- Reflection -------------------------------------------------------------

class PlainNoDrop {
    x: int,
}

interface SubDrop requires baml.Drop {}

test "a class implementing baml.Drop reflects as implementing it" {
    own drop_ty = reflect.Type.of<baml.Drop>();
    assert.is_true(reflect.Type.of<DropResource>().implements(drop_ty))
}

test "a plain class does not implement baml.Drop" {
    own drop_ty = reflect.Type.of<baml.Drop>();
    assert.is_true(!reflect.Type.of<PlainNoDrop>().implements(drop_ty))
}

test "an inherent drop method does not implement baml.Drop" {
    own drop_ty = reflect.Type.of<baml.Drop>();
    assert.is_true(!reflect.Type.of<ManualCleaner>().implements(drop_ty))
}

test "baml.sys.Subprocess implements baml.Drop" {
    own drop_ty = reflect.Type.of<baml.Drop>();
    assert.is_true(reflect.Type.of<baml.sys.Subprocess>().implements(drop_ty))
}

test "ai.stream.Stream implements baml.Drop" {
    own drop_ty = reflect.Type.of<baml.Drop>();
    assert.is_true(reflect.Type.of<ai.stream.Stream<string>>().implements(drop_ty))
}

// `baml.Drop` is `in_class_only`, so no run-time witness may be created for
// it or for a dynamic class whose interface requires it.
function drop_witness_error() -> string {
    {
        own _ = reflect.Interface.implementation<baml.Drop>();
        "unexpected_ok"
    } catch (e) {
        own err: reflect.errors.CompilationError => err.message,
    }
}

test "reflection refuses a run-time baml.Drop witness" {
    assert.contains(drop_witness_error(), "in_class_only")
}

function sub_drop_extends_error() -> string {
    {
        own _ = reflect.Class.extends<SubDrop>("DynamicDrop", {});
        "unexpected_ok"
    } catch (e) {
        own err: reflect.errors.CompilationError => err.message,
    }
}

test "reflection refuses a dynamic class for an interface requiring baml.Drop" {
    assert.contains(sub_drop_extends_error(), "in_class_only")
}
