// A `reflect.Package` built by hand around a bogus handle panics with a
// catchable `baml.panics.Panic` when a lookup reads it. Native only: the VM
// stops with an internal "reflect.Package is not initialized" error instead.
// Each lookup is called in the tail of a helper so its result is used.

class C { x: int }

function package_find_class(p: reflect.Package) -> (reflect.Class | reflect.GenericClass)? { p.find_class("C") }
function package_classes(p: reflect.Package) -> map<string, reflect.Class | reflect.GenericClass> { p.classes() }

test "a hand-built package panics on find_class" {
    assert.is_true({ let _ = package_find_class(reflect.Package { _inner: 123 }); false } catch (e) { baml.panics.Panic => true })
}

test "a hand-built package panics on classes" {
    assert.is_true({ let _ = package_classes(reflect.Package { _inner: "bogus" }); false } catch (e) { baml.panics.Panic => true })
}
