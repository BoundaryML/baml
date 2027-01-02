// User-defined panic classes: any class with an in-body
// `implements baml.panics.Panic {}` raises exactly like the stdlib
// `baml.panics.*` classes. These tests pin each catch form against a user
// panic, a generic user panic, an ordinary user error, and the builtin runtime
// panics, plus how panics cross `spawn`/`await`.

class UserPanic {
    code: int,
    msg: string,
    implements baml.panics.Panic {}
}

class UserBoxPanic<T> {
    value: T,
    implements baml.panics.Panic {}
}

class UserError {
    msg: string,
}

//baml:in_class_only
interface UserSecretMarker {}

interface UserDomainPanic requires baml.panics.Panic {}

function raise_user_panic(code: int) -> int throws never {
    throw UserPanic { code: code, msg: "boom" };
}

function raise_user_box_panic(v: int) -> int throws never {
    throw UserBoxPanic<int> { value: v };
}

function throw_user_error() -> int throws UserError {
    throw UserError { msg: "ordinary" };
}

function divide_ints(a: int, b: int) -> int throws never {
    a / b
}

function index_past_end() -> int throws never {
    own arr = [1, 2, 3];
    arr[10]
}

// --- `_` and `catch_all` skip a user panic ---------------------------------

function user_panic_skips_wildcard() -> int {
    {
        raise_user_panic(11) catch (e) {
            _ => -1,
        }
    } catch (e) {
        own p: UserPanic => p.code,
    }
}

test "a wildcard arm does not swallow a user panic" {
    assert.equal(user_panic_skips_wildcard(), 11)
}

function user_panic_skips_catch_all() -> int {
    {
        raise_user_panic(12) catch_all (e) {
            _ => -1,
        }
    } catch (e) {
        own p: UserPanic => p.code,
    }
}

test "catch_all does not swallow a user panic" {
    assert.equal(user_panic_skips_catch_all(), 12)
}

// --- Arms that do trap a user panic ----------------------------------------

function user_panic_by_class() -> int {
    raise_user_panic(22) catch (e) {
        own p: UserPanic => p.code,
    }
}

test "a user panic is caught by an arm naming its class" {
    assert.equal(user_panic_by_class(), 22)
}

function user_panic_by_interface() -> int {
    raise_user_panic(31) catch (e) {
        baml.panics.Panic => 31,
    }
}

test "a user panic is caught by a baml.panics.Panic arm" {
    assert.equal(user_panic_by_interface(), 31)
}

function user_panic_by_catch_all_panics() -> int {
    raise_user_panic(32) catch_all_panics (e) {
        _ => 32,
    }
}

test "a user panic is caught by catch_all_panics" {
    assert.equal(user_panic_by_catch_all_panics(), 32)
}

// --- An ordinary error is not a panic ---------------------------------------

function user_error_skips_panic_arm() -> int {
    {
        throw_user_error() catch (e) {
            baml.panics.Panic => -1,
        }
    } catch (e) {
        _ => 44,
    }
}

test "a baml.panics.Panic arm does not catch an ordinary error" {
    assert.equal(user_error_skips_panic_arm(), 44)
}

// --- A generic user panic behaves the same ----------------------------------

function user_box_panic_skips_wildcard() -> int {
    {
        raise_user_box_panic(51) catch (e) {
            _ => -1,
        }
    } catch (e) {
        own bp: UserBoxPanic<int> => bp.value,
    }
}

test "a wildcard arm does not swallow a generic user panic" {
    assert.equal(user_box_panic_skips_wildcard(), 51)
}

function user_box_panic_by_interface() -> int {
    raise_user_box_panic(52) catch (e) {
        baml.panics.Panic => 52,
    }
}

test "a generic user panic is caught by a baml.panics.Panic arm" {
    assert.equal(user_box_panic_by_interface(), 52)
}

// --- Builtin runtime panics are baml.panics.Panic ---------------------------

function division_by_zero_by_interface() -> int {
    divide_ints(1, 0) catch (e) {
        baml.panics.Panic => 61,
    }
}

test "division by zero is caught by a baml.panics.Panic arm" {
    assert.equal(division_by_zero_by_interface(), 61)
}

function index_out_of_bounds_by_interface() -> int {
    index_past_end() catch (e) {
        baml.panics.Panic => 62,
    }
}

test "an out-of-bounds index is caught by a baml.panics.Panic arm" {
    assert.equal(index_out_of_bounds_by_interface(), 62)
}

function sys_panic_by_interface() -> int {
    baml.sys.panic("sys_boom") catch (e) {
        baml.panics.Panic => 63,
    }
}

test "baml.sys.panic is caught by a baml.panics.Panic arm" {
    assert.equal(sys_panic_by_interface(), 63)
}

function cancellation_by_interface() -> int {
    scope {
        own fut = spawn {
            baml.sys.sleep(baml.time.Duration.from_seconds(10));
            0
        };
        fut.cancel();
        (await fut) catch (e) {
            baml.panics.Panic => 64,
        }
    }
}

test "awaiting a cancelled future is caught by a baml.panics.Panic arm" {
    assert.equal(cancellation_by_interface(), 64)
}

// --- Panics across spawn/await ----------------------------------------------

function user_panic_through_await() -> int {
    scope {
        own fut = spawn {
            raise_user_panic(71)
        };
        {
            (await fut) catch (e) {
                _ => -1,
            }
        } catch (e) {
            own p: UserPanic => p.code,
        }
    }
}

test "a user panic in a spawned task propagates through await as a panic" {
    assert.equal(user_panic_through_await(), 71)
}

function user_panic_settles_as_panicked() -> bool {
    own outcomes = scope {
        own fut = spawn {
            raise_user_panic(72)
        };
        await baml.future.all_settled([fut])
    };
    match (outcomes[0]) {
        baml.future.Panicked => true,
        _ => false,
    }
}

test "all_settled records a user panic as Panicked" {
    assert.is_true(user_panic_settles_as_panicked())
}

// --- Reflection -------------------------------------------------------------

test "a user panic class implements baml.panics.Panic" {
    own panic_ty = reflect.Type.of<baml.panics.Panic>();
    assert.is_true(reflect.Type.of<UserPanic>().implements(panic_ty))
}

test "a stdlib panic class implements baml.panics.Panic" {
    own panic_ty = reflect.Type.of<baml.panics.Panic>();
    assert.is_true(reflect.Type.of<baml.panics.DivisionByZero>().implements(panic_ty))
}

test "a class without the marker does not implement baml.panics.Panic" {
    own panic_ty = reflect.Type.of<baml.panics.Panic>();
    assert.is_true(!reflect.Type.of<UserError>().implements(panic_ty))
}

// `baml.panics.Panic` is `in_class_only`: no run-time witness may be created
// for it, for a user `in_class_only` interface, or for a dynamic class whose
// interface requires it.
function panic_witness_error() -> string {
    {
        own _ = reflect.Interface.implementation<baml.panics.Panic>();
        "unexpected_ok"
    } catch (e) {
        own err: reflect.errors.CompilationError => err.message,
    }
}

test "reflection refuses a run-time baml.panics.Panic witness" {
    assert.contains(panic_witness_error(), "in_class_only")
}

function user_in_class_only_witness_error() -> string {
    {
        own _ = reflect.Interface.implementation<UserSecretMarker>();
        "unexpected_ok"
    } catch (e) {
        own err: reflect.errors.CompilationError => err.message,
    }
}

test "reflection refuses a run-time witness for a user in_class_only interface" {
    assert.contains(user_in_class_only_witness_error(), "in_class_only")
}

function panic_requiring_extends_error() -> string {
    {
        own _ = reflect.Class.extends<UserDomainPanic>("DynamicPanic", {});
        "unexpected_ok"
    } catch (e) {
        own err: reflect.errors.CompilationError => err.message,
    }
}

test "reflection refuses a dynamic class for an interface requiring baml.panics.Panic" {
    assert.contains(panic_requiring_extends_error(), "in_class_only")
}
