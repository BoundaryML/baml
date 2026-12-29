// Reflection edge cases: closures over a generic `T`, mutually recursive
// aliases, cyclic object graphs, `call_any` defaults and lossy int-to-float
// arguments, `@sap.Skip` fields and values in reflection, special types, nested
// blanket impls, variance in `find_function`, and degenerate constructors.

class Box<T> {
    value: T,
}

interface Labeled {
    function label(self) -> string throws never;
}

class User {
    name: string,
    secret: string @sap.Skip,
    implements Labeled {
        function label(self) -> string throws never { self.name }
    }
}

implement<T extends Labeled> Labeled for Box<T> {
    function label(self) -> string throws never { "box:" + self.value.label() }
}

enum Status {
    Active,
    Hidden @sap.Skip,
}

type MutA = int | MutB[]
type MutB = string | MutA[]
type MutA2 = int | MutB2[]
type MutB2 = string | MutA2[]

class CycleNode {
    id: int,
    next: CycleNode?,
}

function make_boxer<T>(x: T) -> () -> Box<T> throws never {
    () -> { Box<T> { value: x.clone() } }
}

function opt_nullable(a: int, b: int? = 5) -> int throws never {
    match (b) {
        null => -100,
        let n: int => a + n,
    }
}

function takes_float(x: float) -> float throws never {
    x + 0.5
}

function accepts_int_or_str(x: int | string) -> int throws never {
    match (x) {
        let n: int => n,
        let s: string => s.length(),
    }
}

type NarrowArgWideRet = (x: int) -> int | string throws never;
type IncompatibleArg = (x: bool) -> int throws never;
type IntBoxerFn = () -> Box<int> throws never;
type StrBoxerFn = () -> Box<string> throws never;

function own(name: string) -> string {
    "type_kinds.adversarial_edge_cases." + name
}

test "a closure over a generic T has the instantiated function type" {
    let boxer = make_boxer<int>(42);
    assert.is_true(reflect.Type.of_value(boxer) == reflect.Type.of<IntBoxerFn>())
    assert.is_true(reflect.Type.of_value(boxer) != reflect.Type.of<StrBoxerFn>())
    let sig = reflect.signature(boxer);
    assert.equal(sig.name, null)
    assert.equal(sig.args.length(), 0)
    assert.is_true(sig.returns == reflect.Type.of<Box<int>>())
    assert.is_true(sig.errors == reflect.Type.of<never>())
    let called = reflect.call_any<Box<int>, never>(boxer, {}) catch (e) {
        reflect.InvalidArgumentError => Box<int> { value: -1 },
        reflect.errors.CompilationError => Box<int> { value: -2 },
    };
    assert.equal(called.value, 42)
}

test "equal mutually recursive aliases are equal types and render" {
    assert.is_true(reflect.Type.of<MutA>() == reflect.Type.of<MutA2>())
    assert.is_true(reflect.Type.of<MutB>() == reflect.Type.of<MutB2>())
    assert.is_true(reflect.Type.of<MutA>() != reflect.Type.of<MutB>())
    let renders = {
        let _ = reflect.Type.of<MutA>().to_baml();
        true
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    assert.is_true(renders)
}

test "a cyclic object reflects without looping" {
    let n1 = CycleNode { id: 1, next: CycleNode { id: 2, next: null } };
    assert.is_true(reflect.Type.of_value(n1) == reflect.Type.of<CycleNode>())
    let node: reflect.AnyClass = n1;
    assert.equal(node.list_fields().length(), 2)
}

test "call_any tells an omitted default from an explicit null" {
    assert.equal(reflect.call_any<int, never>(opt_nullable, { "a": 10 }), 15)
    assert.equal(reflect.call_any<int, never>(opt_nullable, { "a": 10, "b": null }), -100)
    assert.equal(reflect.call_any<int, never>(opt_nullable, { "a": 10, "b": 7 }), 17)
}

// 2^53 is exact as a float; 2^53 + 1 is not, so it is not a valid float
// argument.
test "call_any widens an int to float only when exact" {
    assert.is_true(reflect.call_any<float, never>(takes_float, { "x": 9007199254740992 }) == 9007199254740992.0)
    let lossy_rejected = {
        let _ = reflect.call_any<float, never>(takes_float, { "x": 9007199254740993 });
        false
    } catch (e) {
        reflect.InvalidArgumentError => true,
        reflect.errors.CompilationError => false,
    };
    assert.is_true(lossy_rejected)
}

test "skipped fields are reflected" {
    let cls = reflect.Type.of<User>().as_class() ?? throw "user";
    let fields = cls.fields();
    assert.equal(fields.length(), 2)
    assert.is_true(!fields[0].has_tag<sap.Skip>())
    assert.equal(fields[1].name, "secret")
    assert.is_true(fields[1].has_tag<sap.Skip>())
}

test "skipped enum values are reflected" {
    let en = reflect.Type.of<Status>().as_enum() ?? throw "status";
    let vals = en.values();
    assert.equal(vals.length(), 2)
    assert.is_true(!vals[0].has_tag<sap.Skip>())
    assert.equal(vals[1].name, "Hidden")
    assert.is_true(vals[1].has_tag<sap.Skip>())
}

test "special types have primitive views and Duration is a class" {
    assert.is_true(reflect.Type.of<never>().as_primitive() != null)
    assert.is_true(reflect.Type.of<unknown>().as_primitive() != null)
    assert.is_true(reflect.Type.of<null>().as_primitive() != null)
    assert.is_true(reflect.Type.of<uint8array>().as_primitive() != null)
    assert.is_true(reflect.Type.of<bigint>().as_primitive() != null)
    assert.is_true(reflect.Type.of<reflect.Type>().as_primitive() != null)
    assert.is_true(reflect.Type.of<baml.time.Duration>().as_class() != null)
}

test "instantiate rejects a runtime-backed class" {
    let rejected = {
        let _ = reflect.Class.instantiate<baml.time.Duration>({});
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    assert.is_true(rejected)
}

test "nested blanket impls apply transitively and only to concrete types" {
    assert.is_true(reflect.Type.of<Box<Box<User>>>().implements(reflect.Type.of<Labeled>()))
    assert.is_true(!reflect.Type.of<Box<Box<int>>>().implements(reflect.Type.of<Labeled>()))
    assert.is_true(!reflect.Type.of<unknown>().implements(reflect.Type.of<Labeled>()))
    assert.is_true(!reflect.Type.of<int | string>().implements(reflect.Type.of<Labeled>()))
}

// A function taking `int | string` and returning `int` is usable as
// `(int) -> int | string`, but not as `(bool) -> int`.
test "find_function accepts a variant-compatible signature only" {
    let pkg = reflect.Package.current();
    let compatible = pkg.find_function<NarrowArgWideRet>(own("accepts_int_or_str")) catch (e) {
        reflect.errors.CompilationError => null,
    };
    assert.is_true(compatible != null)
    let incompatible = {
        let _ = pkg.find_function<IncompatibleArg>(own("accepts_int_or_str"));
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    assert.is_true(incompatible)
}

test "empty and single tuples and duplicate union members" {
    assert.equal(reflect.Tuple.new([]).element_types().length(), 0)
    assert.equal(reflect.Tuple.new([int.type()]).element_types().length(), 1)
    assert.is_true(reflect.Union.new([int.type(), int.type(), string.type()]).as_type() == reflect.Type.of<int | string>())
}
