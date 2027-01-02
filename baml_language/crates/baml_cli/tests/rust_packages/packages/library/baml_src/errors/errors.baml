class NotFound {
    id: string,
}

class ParseError {
    message: string,
}

type Failure = NotFound | ParseError;

rust function find(id: string) -> string throws NotFound

rust function parse(text: string) -> int throws ParseError

rust function either(which: int) -> int throws NotFound | ParseError

rust function either_by_name(which: int) -> int throws Failure

rust function or_text(which: int) -> int throws ParseError | string

rust function or_list(which: int) -> int throws int[] | int

rust function divide(a: int, b: int) -> int throws ParseError

rust function crash() -> int

rust function not_written() -> int

//rust:allow_object_writes
rust function crash_with_handles(numbers: int[]) -> int

//rust:async
rust function crash_async() -> int

function panic_of(f: () -> int throws unknown) -> string {
    { f().to_string() } catch_all_panics (e) {
        borrow p: baml.panics.UserPanic => "user panic: " + p.message,
        borrow p: baml.panics.Todo => "todo: " + p.message,
        baml.panics.DivisionByZero => "division by zero",
        _ => "another error",
    }
}

testset "errors" {
    test "one error class" {
        assert.equal(
            find("a") catch (e) {
                borrow err: NotFound => err.id,
            },
            "found a",
        );
        assert.equal(
            find("") catch (e) {
                borrow err: NotFound => "no " + err.id,
            },
            "no id",
        )
    }
    test "a library's error as a message" {
        assert.equal(
            parse("12") catch (e) {
                ParseError => 0,
            },
            12,
        );
        let message = { parse("x").to_string() } catch (e) {
            borrow err: ParseError => err.message,
        };
        assert.equal(message, "invalid digit found in string")
    }
    test "several error classes" {
        let name = (which: int, f: (int) -> int throws Failure) -> string {
            { f(which).to_string() } catch (e) {
                borrow err: NotFound => "not found " + err.id,
                borrow err: ParseError => "parse error " + err.message,
            }
        };
        for (borrow f in [either, either_by_name]) {
            assert.equal(name(0, f), "0");
            assert.equal(name(1, f), "not found 1");
            assert.equal(name(2, f), "parse error 2")
        }
    }
    test "an error that is not a class" {
        let text = { or_text(1).to_string() } catch (e) {
            borrow err: ParseError => err.message,
            borrow err: string => "text " + err,
        };
        assert.equal(text, "text one")
    }
}

testset "errors that Rust has no type for" {
    test "next to one that it has" {
        let result = { or_list(1) } catch (e) {
            borrow err: int => err,
            borrow err: int[] => err.length(),
        };
        assert.equal(result, 7);
        assert.equal(
            or_list(0) catch (e) {
                _ => -1,
            },
            0,
        )
    }
}

testset "panics" {
    test "become BAML panics" {
        assert.equal(panic_of(() -> { crash() }), "user panic: boom");
        assert.equal(
            panic_of(() -> { crash_with_handles([1]) }),
            "user panic: 1 number",
        );
        assert.equal(panic_of(() -> { crash_async() }), "user panic: later");
        assert.equal(panic_of(() -> { divide(1, 0) }), "division by zero");
        assert.equal(panic_of(() -> { divide(6, 2) }), "3")
    }
    test "a function that is not written yet" {
        assert.equal(
            panic_of(() -> { not_written() }),
            "todo: `root.errors.not_written` isn't written yet",
        )
    }
    test "leave the program working" {
        for (let _ in [1, 2, 3, 4, 5, 6, 7, 8]) {
            panic_of(() -> { crash_async() });
            panic_of(() -> { crash_with_handles([1]) });
        }
        assert.equal(
            find("a") catch (e) {
                NotFound => "",
            },
            "found a",
        )
    }
}
